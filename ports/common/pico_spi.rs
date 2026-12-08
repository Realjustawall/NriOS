use super::hal::pac::{RESETS, SPI1};
use embedded_hal::digital::OutputPin;
use nrios_core::protocol::{self, Frame};

const MAX_TRANSFER: u8 = 32;
const MAX_HZ: u32 = 1_000_000;
const TIMEOUT_US: u32 = 10_000;

pub struct Bus<Cs> {
    device: SPI1,
    chip_select: Option<Cs>,
    divisor: u8,
    clock_hz: u32,
}

impl<Cs: OutputPin<Error = core::convert::Infallible>> Bus<Cs> {
    pub fn new(device: SPI1, chip_select: Option<Cs>, peripheral_hz: u32) -> Self {
        // PL022 requires an even prescale value between 2 and 254.
        let divisor = (2 * peripheral_hz.div_ceil(2 * MAX_HZ)).clamp(2, 254) as u8;
        Self {
            device,
            chip_select,
            divisor,
            clock_hz: peripheral_hz / u32::from(divisor),
        }
    }

    pub fn command(
        &mut self,
        frame: &Frame<'_>,
        out: &mut [u8],
        resets: &mut RESETS,
        now: impl Fn() -> u32,
    ) -> Option<Result<usize, u8>> {
        match (frame.operation, frame.payload) {
            (protocol::SPI_INFO, []) => {
                out[..5].copy_from_slice(&[10, 11, 8, 9, MAX_TRANSFER]);
                out[5..9].copy_from_slice(&self.clock_hz.to_le_bytes());
                Some(Ok(9))
            }
            (protocol::SPI_TRANSFER, &[mode @ 0..=3, ref tx @ ..])
                if !tx.is_empty() && tx.len() <= usize::from(MAX_TRANSFER) =>
            {
                let Some(chip_select) = &mut self.chip_select else {
                    return Some(Err(13));
                };
                let started = now();
                let expired = || now().wrapping_sub(started) >= TIMEOUT_US;
                let controller = &self.device;
                resets.reset().modify(|_, w| w.spi1().set_bit());
                resets.reset().modify(|_, w| w.spi1().clear_bit());
                while resets.reset_done().read().spi1().bit_is_clear() {
                    if expired() {
                        resets.reset().modify(|_, w| w.spi1().set_bit());
                        return Some(Err(protocol::SPI_TIMEOUT));
                    }
                }
                // Motorola SPI, 8-bit data, MSB first. Program the clock mode
                // while disabled, then idle SCK before selecting the target.
                let format = 7 | (u32::from(mode & 1) << 7) | (u32::from(mode & 2) << 5);
                controller.sspcr0().write(|w| unsafe { w.bits(format) });
                controller
                    .sspcpsr()
                    .write(|w| unsafe { w.cpsdvsr().bits(self.divisor) });
                controller.sspcr1().write(|w| w.sse().set_bit());

                chip_select.set_low().unwrap();
                let result = exchange(controller, tx, &mut out[..tx.len()], &expired);
                chip_select.set_high().unwrap();
                if result.is_err() {
                    resets.reset().modify(|_, w| w.spi1().set_bit());
                }
                Some(result.map(|()| tx.len()))
            }
            (protocol::SPI_INFO | protocol::SPI_TRANSFER, _) => Some(Err(3)),
            _ => None,
        }
    }
}

fn exchange(
    device: &SPI1,
    tx: &[u8],
    rx: &mut [u8],
    expired: &impl Fn() -> bool,
) -> Result<(), u8> {
    // At most one byte is outstanding, so the receive FIFO cannot fill up.
    for (&sent, received) in tx.iter().zip(rx) {
        while device.sspsr().read().tnf().bit_is_clear() {
            if expired() {
                return Err(protocol::SPI_TIMEOUT);
            }
        }
        device
            .sspdr()
            .write(|w| unsafe { w.data().bits(u16::from(sent)) });
        while device.sspsr().read().rne().bit_is_clear() {
            if expired() {
                return Err(protocol::SPI_TIMEOUT);
            }
        }
        *received = device.sspdr().read().data().bits() as u8;
    }
    while device.sspsr().read().bsy().bit_is_set() {
        if expired() {
            return Err(protocol::SPI_TIMEOUT);
        }
    }
    Ok(())
}
