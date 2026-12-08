//! Append-only preferences for the optional, separately validated TMP102 sector.
//! The caller owns partition verification and serializes all access.
use crate::{crc32, i2c_modules::TMP102, le16, le32, store::SECTOR};
use embedded_storage::nor_flash::NorFlash;

pub const REGION_LEN: u32 = SECTOR;
const ROW: usize = 16;
pub const CAPACITY: u16 = (REGION_LEN as usize / ROW) as u16;
const MAGIC: [u8; 4] = *b"NRT1";
const COMMIT: [u8; 4] = *b"OKT1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub enabled: bool,
    pub address: u8,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            enabled: true,
            address: 0x48,
        }
    }
}

impl Profile {
    pub fn from_bytes([enabled, address]: [u8; 2]) -> Option<Self> {
        (enabled <= 1 && TMP102.has_address(address)).then_some(Self {
            enabled: enabled == 1,
            address,
        })
    }

    pub fn bytes(self) -> [u8; 2] {
        [u8::from(self.enabled), self.address]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Layout,
    Io,
    Corrupt,
    Full,
    Invalid,
}

#[derive(Default)]
pub struct Journal {
    profile: Profile,
    generation: u16,
    next: u16,
    failed: bool,
}

fn partial(bytes: &[u8], expected: &[u8]) -> bool {
    bytes
        .iter()
        .zip(expected)
        .all(|(&actual, &correct)| actual & correct == correct)
}

impl Journal {
    fn check<F: NorFlash>(flash: &F, base: u32) -> Result<(), Error> {
        if F::READ_SIZE == 0
            || F::WRITE_SIZE == 0
            || !ROW.is_multiple_of(F::READ_SIZE)
            || !4usize.is_multiple_of(F::WRITE_SIZE)
            || !base.is_multiple_of(REGION_LEN)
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
            if row != journal.next || !partial(&bytes[..4], &MAGIC) {
                return Err(Error::Corrupt);
            }
            journal.next = row + 1;
            // No marker means an interrupted first write is possible. A marker
            // can only have started after the entire body was read back.
            let marker = &bytes[12..];
            if marker == [0xff; 4] {
                continue;
            }
            if !partial(marker, &COMMIT)
                || bytes[..4] != MAGIC
                || crc32(&bytes[..8]) != le32(&bytes, 8)
                || le16(&bytes, 6) != journal.generation + 1
            {
                return Err(Error::Corrupt);
            }
            let profile = Profile::from_bytes([bytes[4], bytes[5]]).ok_or(Error::Corrupt)?;
            if marker == COMMIT {
                journal.profile = profile;
                journal.generation += 1;
            }
        }
        Ok(journal)
    }

    pub fn report(&self) -> Result<[u8; 6], Error> {
        if self.failed {
            return Err(Error::Io);
        }
        let [enabled, address] = self.profile.bytes();
        let [gl, gh] = self.generation.to_le_bytes();
        let [rl, rh] = (CAPACITY - self.next).to_le_bytes();
        Ok([enabled, address, gl, gh, rl, rh])
    }

    pub fn profile(&self) -> Result<Profile, Error> {
        if self.failed {
            Err(Error::Io)
        } else {
            Ok(self.profile)
        }
    }

    pub fn save<F: NorFlash>(
        &mut self,
        flash: &mut F,
        base: u32,
        profile: Profile,
    ) -> Result<(), Error> {
        Self::check(flash, base)?;
        if self.failed {
            return Err(Error::Io);
        }
        if Profile::from_bytes(profile.bytes()) != Some(profile) {
            return Err(Error::Invalid);
        }
        if profile == self.profile {
            return Ok(());
        }
        if self.next >= CAPACITY {
            return Err(Error::Full);
        }
        let mut bytes = [0; ROW];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..6].copy_from_slice(&profile.bytes());
        bytes[6..8].copy_from_slice(&(self.generation + 1).to_le_bytes());
        let checksum = crc32(&bytes[..8]).to_le_bytes();
        bytes[8..12].copy_from_slice(&checksum);
        bytes[12..].copy_from_slice(&COMMIT);
        let location = base + u32::from(self.next) * ROW as u32;
        let result = (|| {
            let mut check = [0; ROW];
            flash.read(location, &mut check).map_err(|_| Error::Io)?;
            if check != [0xff; ROW] {
                return Err(Error::Corrupt);
            }
            flash.write(location, &bytes[..12]).map_err(|_| Error::Io)?;
            flash.read(location, &mut check).map_err(|_| Error::Io)?;
            if check[..12] != bytes[..12] || check[12..] != [0xff; 4] {
                return Err(Error::Io);
            }
            flash.write(location + 12, &COMMIT).map_err(|_| Error::Io)?;
            flash.read(location, &mut check).map_err(|_| Error::Io)?;
            if check != bytes {
                return Err(Error::Io);
            }
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
            return result;
        }
        self.generation += 1;
        self.next += 1;
        self.profile = profile;
        Ok(())
    }
}
