//! Cortex-M33 CPU test fixture using the AN505 UART, independent of Pico peripherals.

use crate::runtime::{self, Serial};

pub const CORE_HZ: u32 = 20_000_000;
pub const FLASH_BYTES: u32 = 0; // QEMU loads the ELF into SRAM.
pub const RAM_BYTES: u32 = 32 * 1024;

const UART: usize = 0x5020_0000;
const DATA: usize = UART;
const STATE: usize = UART + 0x04;
const CTRL: usize = UART + 0x08;
const BAUD: usize = UART + 0x10;
const TX_FULL: u32 = 1;
const RX_FULL: u32 = 2;

struct Uart;

impl Uart {
    fn new() -> Self {
        Self::write(BAUD, CORE_HZ / 115_200);
        Self::write(CTRL, 3); // RXEN | TXEN
        Self
    }

    fn read(address: usize) -> u32 {
        // These are word-aligned, memory-mapped CMSDK UART registers.
        unsafe { (address as *const u32).read_volatile() }
    }

    fn write(address: usize, value: u32) {
        unsafe { (address as *mut u32).write_volatile(value) }
    }
}

impl Serial for Uart {
    fn receive(&mut self) -> Result<Option<u8>, ()> {
        Ok((Self::read(STATE) & RX_FULL != 0).then(|| Self::read(DATA) as u8))
    }

    fn send(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            while Self::read(STATE) & TX_FULL != 0 {
                core::hint::spin_loop();
            }
            Self::write(DATA, u32::from(byte));
        }
    }
}

#[cortex_m_rt::entry]
fn main() -> ! {
    runtime::serve(Uart::new(), |frame, out| {
        (frame.operation == nrios_core::protocol::ECM_INFO).then(|| {
            crate::ecm::reply(frame.payload, out, || {
                nrios_core::ecm::Report::new(nrios_core::ecm::Source::An505)
            })
        })
    })
}
