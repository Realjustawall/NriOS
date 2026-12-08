use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use rp235x_hal::{pac, rom_data};

#[path = "layout.rs"]
mod layout;

pub const PAGE: usize = 256;
const XIP: u32 = 0x1000_0000;
const SIGNED_HAZARD3: bool = cfg!(all(target_arch = "riscv32", feature = "signed-apps"));
const CAPACITY: u32 = if SIGNED_HAZARD3 {
    nrios_core::store::REGION_LEN
} else {
    layout::JOURNAL_LEN
};
const BASE: u32 = XIP
    + if SIGNED_HAZARD3 {
        layout::HAZARD3_SIGNED_OFFSET
    } else {
        layout::journal_offset(cfg!(target_arch = "riscv32"))
    };
const END: u32 = BASE + CAPACITY;
const SECTOR: usize = nrios_core::store::SECTOR as usize;

// CFLASH flags select storage addresses and the effective Secure caller.
const SECURE_STORAGE: u32 = 1 << 8;
const ERASE: u32 = 0 << 16;
const PROGRAM: u32 = 1 << 16;
const READ: u32 = 2 << 16;

type Error = NorFlashErrorKind;

pub struct Flash;

pub fn open_store(
    parser: for<'a> fn(
        &'a [u8],
    ) -> Result<nrios_core::package::Package<'a>, nrios_core::package::Error>,
    signed: bool,
) -> nrios_core::store::Store<Flash> {
    nrios_core::store::Store::new_with_payload_offset(
        Flash,
        0,
        nrios_core::store::REGION_LEN,
        parser,
        signed,
        PAGE as u32,
    )
    .expect("Pico 2 flash geometry")
}

fn range(offset: u32, length: usize, alignment: usize) -> Result<u32, Error> {
    let count = u32::try_from(length).map_err(|_| Error::OutOfBounds)?;
    if offset.checked_add(count).is_none_or(|end| end > CAPACITY) {
        return Err(Error::OutOfBounds);
    }
    if !(offset as usize).is_multiple_of(alignment) || !length.is_multiple_of(alignment) {
        return Err(Error::NotAligned);
    }
    Ok(BASE + offset)
}

fn check_layout() -> Result<(), Error> {
    use rom_data::sys_info_api::{FlashDevInfoSize, flash_dev_info};

    let info = flash_dev_info().ok().flatten().ok_or(Error::Other)?;
    // The ROM reports 16 MiB when FLASH_DEVINFO is unconfigured. The selected
    // board profile still limits operations to the standard Pico 2's 4 MiB.
    if !matches!(
        info.cs0_size(),
        FlashDevInfoSize::M4 | FlashDevInfoSize::M16
    ) || !matches!(info.cs1_size(), FlashDevInfoSize::None)
    {
        return Err(Error::Other);
    }
    // Reject remapped images and journals. Storage addresses passed to the ROM
    // below are always absolute and cannot follow an unexpected remap.
    for address in [XIP, BASE, END - 1] {
        if unsafe { rom_data::flash_runtime_to_storage_addr(address) } != address as i32 {
            return Err(Error::Other);
        }
    }
    Ok(())
}

#[cfg(target_arch = "arm")]
fn without_interrupts<T>(operation: impl FnOnce() -> T) -> T {
    cortex_m::interrupt::free(|_| operation())
}

#[cfg(target_arch = "riscv32")]
fn without_interrupts<T>(operation: impl FnOnce() -> T) -> T {
    let previous: u32;
    unsafe {
        core::arch::asm!("csrrci {previous}, mstatus, 8", previous = out(reg) previous, options(nostack))
    };
    let result = operation();
    if previous & 8 != 0 {
        unsafe { core::arch::asm!("csrsi mstatus, 8", options(nostack)) };
    }
    result
}

fn flash_barrier() {
    #[cfg(target_arch = "arm")]
    cortex_m::asm::dmb();
    #[cfg(target_arch = "riscv32")]
    unsafe {
        core::arch::asm!("fence iorw, iorw", options(nostack))
    };
}

fn operation(op: u32, address: u32, length: u32, buffer: *mut u8) -> Result<(), Error> {
    without_interrupts(|| {
        // The firmware starts no second core or DMA, and no app is executing
        // during a command. The ROM keeps execution off XIP during the operation
        // and restores it before returning. Buffers belong to the kernel SRAM.
        let bootram = unsafe { &*pac::BOOTRAM::ptr() };
        let lock = bootram.bootlock1(); // BOOTROM_LOCK_FLASH_OP
        if lock.read().bits() == 0 {
            return Err(Error::Other);
        }
        flash_barrier();
        let status = unsafe { rom_data::flash_op(SECURE_STORAGE | op, address, length, buffer) };
        flash_barrier();
        lock.write(|w| unsafe { w.bits(0) });
        if status == 0 {
            Ok(())
        } else {
            Err(Error::Other)
        }
    })
}

impl ErrorType for Flash {
    type Error = Error;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        let address = range(offset, bytes.len(), Self::READ_SIZE)?;
        if bytes.is_empty() {
            return Ok(());
        }
        check_layout()?;
        operation(READ, address, bytes.len() as u32, bytes.as_mut_ptr())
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
        check_layout()?;
        operation(ERASE, address, length, core::ptr::null_mut())?;
        let mut readback = [0; PAGE];
        for offset in (0..length).step_by(PAGE) {
            operation(READ, address + offset, PAGE as u32, readback.as_mut_ptr())?;
            if !readback.iter().all(|&byte| byte == 0xff) {
                return Err(Error::Other);
            }
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        let mut address = range(offset, bytes.len(), Self::WRITE_SIZE)?;
        if bytes.is_empty() {
            return Ok(());
        }
        check_layout()?;
        let mut remaining = bytes;
        let mut readback = [0; PAGE];
        while !remaining.is_empty() {
            let page_address = address & !(PAGE as u32 - 1);
            let start = (address - page_address) as usize;
            let count = (PAGE - start).min(remaining.len());

            // Commit records and payloads use distinct pages. A page may be
            // programmed once between erases.
            operation(READ, page_address, PAGE as u32, readback.as_mut_ptr())?;
            if !readback.iter().all(|&byte| byte == 0xff) {
                return Err(Error::Other);
            }
            let mut page = [0xffu8; PAGE];
            page[start..start + count].copy_from_slice(&remaining[..count]);
            operation(PROGRAM, page_address, PAGE as u32, page.as_mut_ptr())?;
            operation(READ, page_address, PAGE as u32, readback.as_mut_ptr())?;
            if readback != page {
                return Err(Error::Other);
            }
            address += count as u32;
            remaining = &remaining[count..];
        }
        Ok(())
    }
}
