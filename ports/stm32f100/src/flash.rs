use core::ptr::{read_volatile, write_volatile};
use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

const REGISTERS: usize = 0x4002_2000;
const KEYR: usize = REGISTERS + 4;
const SR: usize = REGISTERS + 12;
const CR: usize = REGISTERS + 16;
const AR: usize = REGISTERS + 20;
const FLASH: usize = 0x0801_0000;
const PAGE: usize = 1024;
const EOP: u32 = 1 << 5;
const ERRORS: u32 = (1 << 4) | (1 << 2);

pub struct Flash;
type Error = NorFlashErrorKind;

impl Flash {
    fn wait() -> Result<(), Error> {
        for _ in 0..4_000_000 {
            let state = reg_read(SR);
            if state & 1 == 0 {
                reg_write(SR, EOP | ERRORS);
                return if state & ERRORS == 0 {
                    Ok(())
                } else {
                    Err(Error::Other)
                };
            }
        }
        Err(Error::Other)
    }

    fn perform(operation: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
        if !crate::stm32_ecm::journal_write_allowed(crate::ecm_report()) {
            return Err(Error::Other);
        }
        Self::wait()?;
        if reg_read(CR) & (1 << 7) != 0 {
            reg_write(KEYR, 0x4567_0123);
            reg_write(KEYR, 0xcdef_89ab);
        }
        if reg_read(CR) & (1 << 7) != 0 {
            return Err(Error::Other);
        }
        let result = operation();
        reg_write(CR, 1 << 7);
        result
    }
}

fn reg_read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn reg_write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn range(offset: u32, length: usize, alignment: usize) -> Result<usize, Error> {
    let offset = offset as usize;
    if !offset.is_multiple_of(alignment) || !length.is_multiple_of(alignment) {
        return Err(Error::NotAligned);
    }
    if offset
        .checked_add(length)
        .is_none_or(|end| end > nrios_core::store::REGION_LEN as usize)
    {
        return Err(Error::OutOfBounds);
    }
    Ok(FLASH + offset)
}

impl ErrorType for Flash {
    type Error = Error;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        let address = range(offset, bytes.len(), 1)?;
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = unsafe { read_volatile((address + index) as *const u8) };
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        nrios_core::store::REGION_LEN as usize
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 2;
    const ERASE_SIZE: usize = nrios_core::store::SECTOR as usize;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let length = to.checked_sub(from).ok_or(Error::OutOfBounds)? as usize;
        let address = range(from, length, Self::ERASE_SIZE)?;
        Self::perform(|| {
            for target in (address..address + length).step_by(PAGE) {
                reg_write(CR, 1 << 1);
                reg_write(AR, target as u32);
                reg_write(CR, (1 << 6) | (1 << 1));
                Self::wait()?;
            }
            Ok(())
        })
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        let mut address = range(offset, bytes.len(), Self::WRITE_SIZE)?;
        Self::perform(|| {
            reg_write(CR, 1);
            for &[lo, hi] in bytes.as_chunks::<2>().0 {
                let value = u16::from_le_bytes([lo, hi]);
                unsafe { write_volatile(address as *mut u16, value) };
                Self::wait()?;
                address += 2;
            }
            Ok(())
        })
    }
}
