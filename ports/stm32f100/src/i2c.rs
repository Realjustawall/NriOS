#[path = "../../common/i2c_service.rs"]
mod service;
#[path = "../../common/i2c_gpio.rs"]
mod transport;

use nrios_core::protocol::Frame;

use super::{SIGNED, clock::Clock, reg_read, reg_write};

const GPIOB: usize = 0x4001_0c00;
const APB2ENR: usize = 0x4002_1018;
const SCL: u8 = 6;
const SDA: u8 = 7;

pub struct Bus {
    initialized: bool,
}

impl Bus {
    pub const fn new() -> Self {
        Self { initialized: false }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        let clock = Clock::new();
        service::command(
            frame,
            out,
            [0x10 | SDA, 0x10 | SCL],
            self.initialized,
            SIGNED,
            || clock.now_us(),
            |address, write, read| self.exchange(&clock, address, write, read),
        )
    }

    fn exchange(
        &mut self,
        clock: &Clock,
        address: u8,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), u8> {
        if !self.initialized {
            reg_write(APB2ENR, reg_read(APB2ENR) | (1 << 3));
            let _ = reg_read(APB2ENR);
            // External 3.3 V pull-ups hold both lines high. Preload the output
            // register before setting CRL to 2 MHz open-drain GPIO mode.
            reg_write(GPIOB + 0x10, (1 << SCL) | (1 << SDA));
            let mask = (0xf << (4 * SCL)) | (0xf << (4 * SDA));
            let mode = (0x6 << (4 * SCL)) | (0x6 << (4 * SDA));
            reg_write(GPIOB, (reg_read(GPIOB) & !mask) | mode);
            self.initialized = true;
        }
        transport::exchange(&mut GpioLines(clock), address, write, read)
    }
}

struct GpioLines<'a>(&'a Clock);

fn drive(pin: u8, release: bool) {
    reg_write(GPIOB + 0x10, 1 << if release { pin } else { pin + 16 });
}

fn high(pin: u8) -> bool {
    reg_read(GPIOB + 0x08) & (1 << pin) != 0
}

impl transport::Lines for GpioLines<'_> {
    fn set_scl(&mut self, release: bool) {
        drive(SCL, release);
    }

    fn set_sda(&mut self, release: bool) {
        drive(SDA, release);
    }

    fn scl(&mut self) -> bool {
        high(SCL)
    }

    fn sda(&mut self) -> bool {
        high(SDA)
    }

    fn now_us(&mut self) -> u32 {
        self.0.now_us()
    }
}
