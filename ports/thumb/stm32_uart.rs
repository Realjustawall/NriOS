use core::ptr::{read_volatile, write_volatile};

use super::runtime::Serial;

pub struct Usart<const BASE: usize>;

impl<const BASE: usize> Serial for Usart<BASE> {
    fn receive(&mut self) -> Result<Option<u8>, ()> {
        let status = unsafe { read_volatile(BASE as *const u32) };
        if status & (1 << 5) == 0 {
            return Ok(None);
        }
        let byte = unsafe { read_volatile((BASE + 4) as *const u32) } as u8;
        if status & 0x0f != 0 {
            Err(())
        } else {
            Ok(Some(byte))
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            unsafe {
                while read_volatile(BASE as *const u32) & (1 << 7) == 0 {}
                write_volatile((BASE + 4) as *mut u32, u32::from(byte));
            }
        }
    }
}
