#[path = "../../common/i2c_service.rs"]
mod service;
#[path = "../../common/i2c_gpio.rs"]
mod transport;

use nrios_core::protocol::Frame;

use super::{GPIOB, RCC_AHB1ENR, SIGNED, enable, field, now_us, reg_read, reg_write};

const SCL: u8 = 8;
const SDA: u8 = 9;

pub struct Bus {
    initialized: bool,
}

impl Bus {
    pub const fn new() -> Self {
        Self { initialized: false }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        service::command(
            frame,
            out,
            [0x10 | SDA, 0x10 | SCL],
            self.initialized,
            SIGNED,
            now_us,
            |address, write, read| self.exchange(address, write, read),
        )
    }

    fn exchange(&mut self, address: u8, write: &[u8], read: &mut [u8]) -> Result<(), u8> {
        if !self.initialized {
            enable(RCC_AHB1ENR, 1 << 1);
            // Preload released levels and select open drain before setting the
            // GPIOs to output mode. The bus uses external pull-ups to 3.3 V.
            reg_write(GPIOB + 0x18, (1 << SCL) | (1 << SDA));
            for pin in [SCL, SDA] {
                field(GPIOB + 0x04, pin, 1, 1);
                field(GPIOB + 0x0c, 2 * pin, 3, 0);
                field(GPIOB + 0x08, 2 * pin, 3, 1);
                field(GPIOB, 2 * pin, 3, 1);
            }
            self.initialized = true;
        }
        transport::exchange(&mut GpioLines, address, write, read)
    }
}

struct GpioLines;

fn drive(pin: u8, release: bool) {
    reg_write(GPIOB + 0x18, 1 << if release { pin } else { pin + 16 });
}

fn high(pin: u8) -> bool {
    reg_read(GPIOB + 0x10) & (1 << pin) != 0
}

impl transport::Lines for GpioLines {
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
        now_us()
    }
}
