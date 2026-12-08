use embedded_storage::nor_flash::NorFlash;

use crate::package::{self, MAX_INSTALL, Metadata, Package};
use crate::{crc32, le32};

pub const SECTOR: u32 = 4096;
pub const SLOTS: usize = 2;
pub const REGION_LEN: u32 = SECTOR * 2 * SLOTS as u32;
const HEADER: usize = 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Flash,
    Layout,
    InvalidPackage(package::Error),
    Full,
    Missing,
    GenerationExhausted,
    Conflict,
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub app_id: u32,
    pub generation: u32,
    pub tag: u32,
}

#[derive(Clone, Copy)]
struct Record {
    generation: u32,
    length: usize,
    metadata: Option<Metadata>,
    tag: u32,
    bank: usize,
}

type Parser = for<'a> fn(&'a [u8]) -> Result<Package<'a>, package::Error>;

pub struct Store<F> {
    flash: F,
    base: u32,
    parser: Parser,
    monotonic_versions: bool,
    payload_offset: u32,
    bank_size: u32,
}

impl<F: NorFlash> Store<F> {
    pub fn new(flash: F, base: u32, length: u32) -> Result<Self, Error> {
        Self::new_with_parser(flash, base, length, |bytes| Package::parse(bytes), false)
    }

    pub fn new_with_parser(
        flash: F,
        base: u32,
        length: u32,
        parser: Parser,
        monotonic_versions: bool,
    ) -> Result<Self, Error> {
        Self::new_with_payload_offset(
            flash,
            base,
            length,
            parser,
            monotonic_versions,
            HEADER as u32,
        )
    }

    /// Keep the commit record and the payload in separate flash program pages.
    pub fn new_with_payload_offset(
        flash: F,
        base: u32,
        length: u32,
        parser: Parser,
        monotonic_versions: bool,
        payload_offset: u32,
    ) -> Result<Self, Error> {
        if F::ERASE_SIZE != SECTOR as usize {
            return Err(Error::Layout);
        }
        Self::new_with_flash_geometry(
            flash,
            base,
            length,
            parser,
            monotonic_versions,
            payload_offset,
        )
    }

    /// Use one erase unit per journal bank on devices with larger flash sectors.
    pub fn new_with_flash_geometry(
        flash: F,
        base: u32,
        length: u32,
        parser: Parser,
        monotonic_versions: bool,
        payload_offset: u32,
    ) -> Result<Self, Error> {
        let bank_size = u32::try_from(F::ERASE_SIZE).map_err(|_| Error::Layout)?;
        let region_len = bank_size
            .checked_mul((2 * SLOTS) as u32)
            .ok_or(Error::Layout)?;
        let end = base.checked_add(region_len).ok_or(Error::Layout)?;
        if bank_size < MAX_INSTALL as u32 + HEADER as u32
            || !base.is_multiple_of(bank_size)
            || length != region_len
            || payload_offset < HEADER as u32
            || payload_offset > bank_size - MAX_INSTALL as u32
            || !payload_offset.is_multiple_of(4)
            || end as usize > flash.capacity()
            || F::READ_SIZE == 0
            || F::WRITE_SIZE == 0
            || !4usize.is_multiple_of(F::READ_SIZE)
            || !4usize.is_multiple_of(F::WRITE_SIZE)
        {
            return Err(Error::Layout);
        }
        Ok(Self {
            flash,
            base,
            parser,
            monotonic_versions,
            payload_offset,
            bank_size,
        })
    }

    pub fn into_flash(self) -> F {
        self.flash
    }

    fn address(&self, slot: usize, bank: usize) -> u32 {
        self.base + (slot * 2 + bank) as u32 * self.bank_size
    }

    fn scan_bank(
        &mut self,
        slot: usize,
        bank: usize,
        identity: bool,
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<Option<Record>, Error> {
        let address = self.address(slot, bank);
        let mut header = [0; HEADER];
        self.flash
            .read(address, &mut header)
            .map_err(|_| Error::Flash)?;
        if &header[..4] != b"NRS1" || crc32(&header[..16]) != le32(&header, 16) {
            return Ok(None);
        }
        let generation = le32(&header, 4);
        let length = le32(&header, 8) as usize;
        let payload_crc = le32(&header, 12);
        if generation == 0 || length > MAX_INSTALL || !length.is_multiple_of(4) {
            return Ok(None);
        }
        let mut tag = 0;
        let metadata = if length == 0 {
            if payload_crc != crc32(&[]) {
                return Ok(None);
            }
            None
        } else {
            let payload = &mut scratch[..length];
            self.flash
                .read(address + self.payload_offset, payload)
                .map_err(|_| Error::Flash)?;
            if crc32(payload) != payload_crc {
                return Ok(None);
            }
            match (self.parser)(payload) {
                Ok(package) => {
                    tag = if identity {
                        package.export_tag()
                    } else {
                        payload_crc
                    };
                    Some(package.metadata)
                }
                Err(_) => return Ok(None),
            }
        };
        Ok(Some(Record {
            generation,
            length,
            metadata,
            tag,
            bank,
        }))
    }

    fn current(
        &mut self,
        slot: usize,
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<Option<Record>, Error> {
        self.current_with_identity(slot, scratch, false)
    }

    fn current_with_identity(
        &mut self,
        slot: usize,
        scratch: &mut [u8; MAX_INSTALL],
        identity: bool,
    ) -> Result<Option<Record>, Error> {
        let a = self.scan_bank(slot, 0, identity, scratch)?;
        let b = self.scan_bank(slot, 1, identity, scratch)?;
        match (a, b) {
            (Some(a), Some(b)) if a.generation == b.generation => Err(Error::Conflict),
            (Some(a), Some(b)) => Ok(Some(if a.generation > b.generation { a } else { b })),
            (a, b) => Ok(a.or(b)),
        }
    }

    pub fn identities(
        &mut self,
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<[Option<Identity>; SLOTS], Error> {
        let mut result = [None; SLOTS];
        for (slot, entry) in result.iter_mut().enumerate() {
            *entry = self
                .current_with_identity(slot, scratch, true)?
                .and_then(|record| {
                    record.metadata.map(|metadata| Identity {
                        app_id: metadata.id,
                        generation: record.generation,
                        tag: record.tag,
                    })
                });
        }
        Ok(result)
    }

    pub fn list(
        &mut self,
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<[Option<Metadata>; SLOTS], Error> {
        let mut result = [None; SLOTS];
        for (slot, entry) in result.iter_mut().enumerate() {
            *entry = self
                .current(slot, scratch)?
                .and_then(|record| record.metadata);
        }
        Ok(result)
    }

    pub fn install(
        &mut self,
        payload: &[u8],
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<Metadata, Error> {
        let metadata = (self.parser)(payload)
            .map_err(Error::InvalidPackage)?
            .metadata;
        let mut free = None;
        for slot in 0..SLOTS {
            let current = self.current(slot, scratch)?;
            match current.and_then(|record| record.metadata) {
                Some(installed) if installed.id == metadata.id => {
                    if self.monotonic_versions && metadata.version < installed.version {
                        return Err(Error::Rollback);
                    }
                    if self.monotonic_versions && metadata.version == installed.version {
                        let record = current.ok_or(Error::Conflict)?;
                        if record.length == payload.len() {
                            let old = &mut scratch[..record.length];
                            let address = self.address(slot, record.bank);
                            self.flash
                                .read(address + self.payload_offset, old)
                                .map_err(|_| Error::Flash)?;
                            if old == payload {
                                return Ok(installed);
                            }
                        }
                        return Err(Error::Rollback);
                    }
                    self.commit(slot, current, payload, scratch)?;
                    return Ok(metadata);
                }
                None if free.is_none() => free = Some((slot, current)),
                _ => {}
            }
        }
        let (slot, current) = free.ok_or(Error::Full)?;
        self.commit(slot, current, payload, scratch)?;
        Ok(metadata)
    }

    fn find(&mut self, id: u32, scratch: &mut [u8; MAX_INSTALL]) -> Result<(usize, Record), Error> {
        for slot in 0..SLOTS {
            if let Some(record) = self.current(slot, scratch)?
                && record.metadata.is_some_and(|metadata| metadata.id == id)
            {
                return Ok((slot, record));
            }
        }
        Err(Error::Missing)
    }

    fn find_revision(&mut self, id: u32, scratch: &mut [u8; MAX_INSTALL]) -> Result<(usize, Record, Metadata), Error> {
        for slot in 0..SLOTS {
            if let Some(record) = self.current_with_identity(slot, scratch, true)?
                && let Some(metadata) = record.metadata.filter(|metadata| metadata.id == id)
            {
                return Ok((slot, record, metadata));
            }
        }
        Err(Error::Missing)
    }

    pub fn revision(&mut self, id: u32, scratch: &mut [u8; MAX_INSTALL]) -> Result<(Identity, Metadata), Error> {
        let (_, record, metadata) = self.find_revision(id, scratch)?;
        Ok((Identity { app_id: id, generation: record.generation, tag: record.tag }, metadata))
    }

    /// Development-only operation. None means the requested installed revision is stale.
    pub fn rename_unsigned(
        &mut self,
        expected: Identity,
        name: &[u8],
        scratch: &mut [u8; MAX_INSTALL],
        replacement: &mut [u8; MAX_INSTALL],
    ) -> Result<Option<Metadata>, Error> {
        if self.monotonic_versions {
            return Err(Error::InvalidPackage(package::Error::Signature));
        }
        if !(1..=16).contains(&name.len()) || name.iter().all(|byte| *byte == b' ')
            || !name.iter().all(|byte| (32..=126).contains(byte))
        {
            return Err(Error::InvalidPackage(package::Error::Invalid));
        }
        let (slot, record, metadata) = self.find_revision(expected.app_id, scratch)?;
        if record.generation != expected.generation || record.tag != expected.tag {
            return Ok(None);
        }
        let bytes = &mut replacement[..record.length];
        let address = self.address(slot, record.bank);
        self.flash.read(address + self.payload_offset, bytes).map_err(|_| Error::Flash)?;
        let installed = (self.parser)(bytes).map_err(Error::InvalidPackage)?;
        if installed.metadata != metadata || installed.export_tag() != expected.tag {
            return Ok(None);
        }
        if !bytes.starts_with(b"NRA1") {
            return Err(Error::InvalidPackage(package::Error::Signature));
        }
        let mut next_name = [0; 16];
        next_name[..name.len()].copy_from_slice(name);
        if metadata.name == next_name {
            return Ok(Some(metadata));
        }
        bytes[24..40].copy_from_slice(&next_name);
        let checksum = crc32(&bytes[..44]);
        bytes[44..48].copy_from_slice(&checksum.to_le_bytes());
        let next = (self.parser)(bytes).map_err(Error::InvalidPackage)?.metadata;
        self.commit(slot, Some(record), bytes, scratch)?;
        Ok(Some(next))
    }

    pub fn remove(&mut self, id: u32, scratch: &mut [u8; MAX_INSTALL]) -> Result<(), Error> {
        let (slot, record) = self.find(id, scratch)?;
        self.commit(slot, Some(record), &[], scratch)
    }

    pub fn load<'a>(
        &mut self,
        id: u32,
        output: &'a mut [u8; MAX_INSTALL],
    ) -> Result<Package<'a>, Error> {
        let (slot, record) = self.find(id, output)?;
        let address = self.address(slot, record.bank);
        let bytes = &mut output[..record.length];
        self.flash
            .read(address + self.payload_offset, bytes)
            .map_err(|_| Error::Flash)?;
        (self.parser)(bytes).map_err(Error::InvalidPackage)
    }

    fn commit(
        &mut self,
        slot: usize,
        current: Option<Record>,
        payload: &[u8],
        scratch: &mut [u8; MAX_INSTALL],
    ) -> Result<(), Error> {
        let (bank, generation) = match current {
            Some(record) => (
                1 - record.bank,
                record
                    .generation
                    .checked_add(1)
                    .ok_or(Error::GenerationExhausted)?,
            ),
            None => (0, 1),
        };
        let address = self.address(slot, bank);
        let mut header = [0u8; HEADER];
        header[..4].copy_from_slice(b"NRS1");
        header[4..8].copy_from_slice(&generation.to_le_bytes());
        header[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        header[12..16].copy_from_slice(&crc32(payload).to_le_bytes());
        let header_crc = crc32(&header[..16]);
        header[16..].copy_from_slice(&header_crc.to_le_bytes());

        self.flash
            .erase(address, address + self.bank_size)
            .map_err(|_| Error::Flash)?;
        if !payload.is_empty() {
            self.flash
                .write(address + self.payload_offset, payload)
                .map_err(|_| Error::Flash)?;
            let check = &mut scratch[..payload.len()];
            self.flash
                .read(address + self.payload_offset, check)
                .map_err(|_| Error::Flash)?;
            if check != payload {
                return Err(Error::Flash);
            }
        }
        self.flash
            .write(address, &header)
            .map_err(|_| Error::Flash)?;
        let mut check = [0u8; HEADER];
        self.flash
            .read(address, &mut check)
            .map_err(|_| Error::Flash)?;
        if check != header {
            return Err(Error::Flash);
        }
        Ok(())
    }
}
