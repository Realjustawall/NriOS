use core::ptr::{read_volatile, write_volatile};
use nrios_core::protocol;

use super::reg_read;

const RXNE: u32 = 1 << 0;
const TXE: u32 = 1 << 1;
const BUSY: u32 = 1 << 7;
pub const COMMON_ERRORS: u32 = (1 << 4) | (1 << 5) | (1 << 6);

pub fn exchange(
    spi: usize,
    tx: &[u8],
    rx: &mut [u8],
    started: u32,
    errors: u32,
    now_us: impl Fn() -> u32,
) -> Result<(), u8> {
    let data = (spi + 0x0c) as *mut u8;
    let wait = |mask, expected| loop {
        let status = reg_read(spi + 0x08);
        if status & errors != 0 {
            break Err(protocol::SPI_BUS_ERROR);
        }
        if status & mask == expected {
            break Ok(());
        }
        if now_us().wrapping_sub(started) >= 10_000 {
            break Err(protocol::SPI_TIMEOUT);
        }
    };
    for (&sent, received) in tx.iter().zip(rx) {
        wait(TXE, TXE)?;
        unsafe { write_volatile(data, sent) };
        wait(RXNE, RXNE)?;
        *received = unsafe { read_volatile(data) };
    }
    wait(TXE | BUSY, TXE)
}
