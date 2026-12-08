use nrios_core::gpio::{Config, Mode, Pull};
use nrios_core::protocol::{self, Frame};

use super::{reg_read, reg_write};

const GPIOA: usize = 0x4002_0000;
const PINS: [u8; 2] = [1, 2];

pub struct Gpio {
    configs: [Config; 2],
}

impl Gpio {
    pub fn new() -> Self {
        let gpio = Self {
            configs: [Config::default(); 2],
        };
        for index in 0..PINS.len() {
            gpio.apply(index);
        }
        gpio
    }

    fn level(index: usize, high: bool) {
        let shift = PINS[index] + if high { 0 } else { 16 };
        reg_write(GPIOA + 0x18, 1 << shift);
    }

    fn apply(&self, index: usize) {
        let pin = PINS[index];
        let config = self.configs[index];
        let mode = match config.mode {
            Mode::Free => 3, // Analog input disables the digital output/input path.
            Mode::Input => 0,
            Mode::Output => {
                Self::level(index, config.initial_high);
                reg_write(GPIOA + 0x04, reg_read(GPIOA + 0x04) & !(1 << pin));
                1
            }
        };
        let pull = match config.pull {
            Pull::Floating => 0,
            Pull::Up => 1,
            Pull::Down => 2,
        };
        let shift = pin * 2;
        reg_write(
            GPIOA + 0x0c,
            (reg_read(GPIOA + 0x0c) & !(3 << shift)) | (pull << shift),
        );
        reg_write(GPIOA, (reg_read(GPIOA) & !(3 << shift)) | (mode << shift));
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        let result = match (frame.operation, frame.payload) {
            (protocol::GPIO_LIST, []) => Ok(()),
            (protocol::GPIO_CONFIGURE, &[pin, mode, initial, pull]) => {
                match (
                    PINS.iter().position(|&id| id == pin),
                    Config::from_bytes([mode, initial, pull]),
                ) {
                    (Some(index), Some(config)) => {
                        self.configs[index] = config;
                        self.apply(index);
                        Ok(())
                    }
                    (None, _) => Err(10),
                    (_, None) => Err(3),
                }
            }
            (protocol::GPIO_WRITE, &[pin, level @ 0..=1]) => {
                match PINS.iter().position(|&id| id == pin) {
                    Some(index) if self.configs[index].mode == Mode::Output => {
                        Self::level(index, level != 0);
                        Ok(())
                    }
                    _ => Err(10),
                }
            }
            (protocol::GPIO_LIST | protocol::GPIO_CONFIGURE | protocol::GPIO_WRITE, _) => Err(3),
            _ => return None,
        };
        Some(result.map(|()| {
            out[0] = PINS.len() as u8;
            for (index, &pin) in PINS.iter().enumerate() {
                let config = self.configs[index];
                let high = match config.mode {
                    Mode::Free => false,
                    Mode::Input => reg_read(GPIOA + 0x10) & (1 << pin) != 0,
                    Mode::Output => reg_read(GPIOA + 0x14) & (1 << pin) != 0,
                };
                let [mode, initial, pull] = config.bytes();
                let at = 1 + index * 5;
                out[at..at + 5].copy_from_slice(&[pin, mode, initial, pull, u8::from(high)]);
            }
            11
        }))
    }
}
