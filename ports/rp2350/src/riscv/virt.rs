use crate::{MachineTimer, Serial};
use core::ptr::{read_volatile, write_volatile};

// QEMU virt exposes a byte-spaced 16550 UART and an ACLINT machine timer.
const UART: *mut u8 = 0x1000_0000 as *mut u8;
const MTIME: usize = 0x0200_bff8;
const MTIMECMP_HART0: usize = 0x0200_4000;

struct Uart;

impl Serial for Uart {
    fn receive(&mut self) -> Result<Option<u8>, ()> {
        unsafe {
            let status = read_volatile(UART.add(5));
            if status & 1 == 0 {
                return Ok(None);
            }
            let byte = read_volatile(UART);
            if status & 0x1e == 0 {
                Ok(Some(byte))
            } else {
                Err(())
            }
        }
    }

    fn send(&mut self, response: &[u8]) {
        unsafe {
            for &byte in response {
                while read_volatile(UART.add(5)) & 0x20 == 0 {}
                write_volatile(UART, byte);
            }
        }
    }
}

#[riscv_rt::entry]
fn main() -> ! {
    crate::serve(
        Uart,
        MachineTimer::new(MTIME, MTIMECMP_HART0, 10),
        false,
        |_, _| None,
    )
}
