use core::ptr::{read_volatile, write_volatile};
use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

const START: usize = 0x0808_0000;
const SECTOR_SIZE: usize = 128 * 1024;
pub const CAPACITY: u32 = (4 * SECTOR_SIZE) as u32;
const FIRST_SECTOR: u32 = 8;
const DEVICE_ID: *const u32 = 0xe004_2000usize as _;
const FLASH_SIZE_KIB: *const u16 = 0x1fff_7a22usize as _;
const ACR: *mut u32 = 0x4002_3c00usize as _;
const KEYR: *mut u32 = 0x4002_3c04usize as _;
const SR: *mut u32 = 0x4002_3c0cusize as _;
const CR: *mut u32 = 0x4002_3c10usize as _;
const BUSY: u32 = 1 << 16;
const LOCK: u32 = 1 << 31;
const ERROR: u32 = (1 << 1) | (0xf << 4);
const EOP: u32 = 1;
const WORD_PROGRAM: u32 = 2 << 8; // PSIZE x32, for a 2.7–3.6 V supply.
const CACHE_ENABLE: u32 = 1 << 10;
const CACHE_RESET: u32 = 1 << 12;

pub struct Flash;
type FlashError = NorFlashErrorKind;

fn range(offset: u32, len: usize, align: usize) -> Result<usize, FlashError> {
    // The F405/F407 device ID is shared by several densities. Check the
    // factory flash-size word before addressing any of the high sectors.
    if unsafe {
        read_volatile(DEVICE_ID) & 0x0fff != 0x413 || read_volatile(FLASH_SIZE_KIB) != 1024
    } {
        return Err(FlashError::Other);
    }
    let offset = offset as usize;
    if offset > CAPACITY as usize || len > CAPACITY as usize - offset {
        return Err(FlashError::OutOfBounds);
    }
    if !offset.is_multiple_of(align) || !len.is_multiple_of(align) {
        return Err(FlashError::NotAligned);
    }
    Ok(START + offset)
}

fn flash_operation(op: impl FnOnce() -> Result<(), FlashError>) -> Result<(), FlashError> {
    // All operations use the main bank, which can stall instruction fetch.
    // The UART kernel owns the flash controller and only invokes it between apps.
    cortex_m::interrupt::free(|_| unsafe {
        if !crate::stm32_ecm::journal_write_allowed(crate::ecm_report()) {
            return Err(FlashError::Other);
        }
        while read_volatile(SR) & BUSY != 0 {}
        if read_volatile(CR) & LOCK != 0 {
            write_volatile(KEYR, 0x4567_0123);
            write_volatile(KEYR, 0xcdef_89ab);
            if read_volatile(CR) & LOCK != 0 {
                return Err(FlashError::Other);
            }
        }
        write_volatile(SR, ERROR | EOP);
        let result = op();
        write_volatile(CR, LOCK);

        // Disable the data cache before resetting it, then restore its setting.
        let acr = read_volatile(ACR) & !CACHE_RESET;
        write_volatile(ACR, acr & !CACHE_ENABLE);
        write_volatile(ACR, (acr & !CACHE_ENABLE) | CACHE_RESET);
        write_volatile(ACR, acr);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        result
    })
}

fn finish() -> Result<(), FlashError> {
    unsafe {
        while read_volatile(SR) & BUSY != 0 {}
        let status = read_volatile(SR);
        write_volatile(SR, status & (ERROR | EOP));
        if status & ERROR == 0 {
            Ok(())
        } else {
            Err(FlashError::Other)
        }
    }
}

impl ErrorType for Flash {
    type Error = FlashError;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), FlashError> {
        let address = range(offset, bytes.len(), Self::READ_SIZE)?;
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = unsafe { read_volatile((address + index) as *const u8) };
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        CAPACITY as usize
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), FlashError> {
        let len = to.checked_sub(from).ok_or(FlashError::OutOfBounds)? as usize;
        range(from, len, SECTOR_SIZE)?;
        if len == 0 {
            return Ok(());
        }
        flash_operation(|| unsafe {
            let first = FIRST_SECTOR + from / SECTOR_SIZE as u32;
            for sector in first..first + (len / SECTOR_SIZE) as u32 {
                let control = WORD_PROGRAM | (sector << 3) | (1 << 1);
                write_volatile(CR, control);
                write_volatile(CR, control | (1 << 16));
                finish()?;
            }
            Ok(())
        })
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), FlashError> {
        let address = range(offset, bytes.len(), Self::WRITE_SIZE)?;
        if bytes.is_empty() {
            return Ok(());
        }
        let (words, _) = bytes.as_chunks::<4>();
        flash_operation(|| unsafe {
            write_volatile(CR, WORD_PROGRAM | 1);
            for (index, word) in words.iter().enumerate() {
                let destination = (address + index * 4) as *mut u32;
                let data = u32::from_le_bytes(*word);
                if read_volatile(destination) != u32::MAX {
                    return Err(FlashError::Other);
                }
                write_volatile(destination, data);
                finish()?;
            }
            Ok(())
        })
    }
}
