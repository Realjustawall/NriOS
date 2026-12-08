use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

pub const OFFSET: u32 = 0x1f_0000;
const XIP: u32 = 0x1000_0000;
const PAGE: usize = 256;
const CAPACITY: u32 = nrios_core::store::REGION_LEN + nrios_core::gpio::REGION_LEN;
const SECTOR: usize = nrios_core::store::SECTOR as usize;

pub struct Flash;
type Error = NorFlashErrorKind;

fn range(offset: u32, length: usize, align: usize) -> Result<u32, Error> {
    let count = u32::try_from(length).map_err(|_| Error::OutOfBounds)?;
    if offset.checked_add(count).is_none_or(|end| end > CAPACITY) {
        return Err(Error::OutOfBounds);
    }
    if !(offset as usize).is_multiple_of(align) || !length.is_multiple_of(align) {
        return Err(Error::NotAligned);
    }
    Ok(OFFSET + offset)
}

fn mapped(offset: u32, length: usize) -> &'static [u8] {
    // All callers access the fixed board-profile region with XIP enabled.
    unsafe { core::slice::from_raw_parts((XIP + offset) as *const u8, length) }
}

impl ErrorType for Flash {
    type Error = Error;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        let start = range(offset, bytes.len(), Self::READ_SIZE)?;
        bytes.copy_from_slice(mapped(start, bytes.len()));
        Ok(())
    }

    fn capacity(&self) -> usize {
        CAPACITY as usize
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let length = to.checked_sub(from).ok_or(Error::OutOfBounds)?;
        let address = range(from, length as usize, SECTOR)?;
        if length == 0 {
            return Ok(());
        }
        // The firmware starts no second core or DMA, and no application is
        // executing during requests. The driver switches to RAM while XIP is off.
        cortex_m::interrupt::free(|_| unsafe {
            rp2040_flash::flash::flash_range_erase(address, length, true);
        });
        if mapped(address, length as usize)
            .iter()
            .any(|&byte| byte != 0xff)
        {
            return Err(Error::Other);
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        let mut address = range(offset, bytes.len(), Self::WRITE_SIZE)?;
        let mut remaining = bytes;
        while !remaining.is_empty() {
            let page_address = address & !((PAGE as u32) - 1);
            let start = (address - page_address) as usize;
            let count = (PAGE - start).min(remaining.len());

            // Each journal location is written once after erase. In particular,
            // the app payload begins on a different physical page than its header.
            if mapped(page_address, PAGE).iter().any(|&byte| byte != 0xff) {
                return Err(Error::Other);
            }
            let mut page = [0xffu8; PAGE];
            page[start..start + count].copy_from_slice(&remaining[..count]);
            // page is on the exclusively owned kernel stack in SRAM.
            cortex_m::interrupt::free(|_| unsafe {
                rp2040_flash::flash::flash_range_program(page_address, &page, true);
            });
            if mapped(page_address, PAGE) != page {
                return Err(Error::Other);
            }
            address += count as u32;
            remaining = &remaining[count..];
        }
        Ok(())
    }
}
