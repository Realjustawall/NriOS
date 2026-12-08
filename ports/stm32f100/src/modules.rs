#[path = "../../thumb/stm32_spi.rs"]
mod spi_transport;

use nrios_core::protocol::{self, Frame};

use super::{clock::Clock, i2c, reg_read, reg_write};

const GPIOB: usize = 0x4001_0c00;
const GPIOC: usize = 0x4001_1000;
const APB1RSTR: usize = 0x4002_1010;
const APB2ENR: usize = 0x4002_1018;
const APB1ENR: usize = 0x4002_101c;
const SPI2: usize = 0x4000_3800;
const SPI2_ENABLE: u32 = 1 << 14;
const SPI_LIMIT: usize = 32;
const SPI_HZ: u32 = 1_000_000;
const SPI_CS: u8 = 12;
const SPI_SCK: u8 = 13;
const SPI_MISO: u8 = 14;
const SPI_MOSI: u8 = 15;
const ADC1: usize = 0x4001_2400;
const ADC_EOC: u32 = 1 << 1;
const ADC_ENABLE: u32 = 1;
const ADC_CALIBRATE: u32 = 1 << 2;
const ADC_RESET_CALIBRATION: u32 = 1 << 3;
const ADC_SOFTWARE_TRIGGER: u32 = (7 << 17) | (1 << 20);
const ADC_START: u32 = 1 << 22;
const ADC_PIN: u8 = 0;
const ADC_CHANNEL: u32 = 10;

#[cfg(not(feature = "qemu-volatile"))]
const TIM3: usize = 0x4000_0400;
#[cfg(not(feature = "qemu-volatile"))]
const PWM_PIN: u8 = 0;
#[cfg(not(feature = "qemu-volatile"))]
const PWM_HZ: u16 = 1_000;
#[cfg(not(feature = "qemu-volatile"))]
const PWM_PERIOD: u32 = 1_000;

pub struct Modules {
    i2c: i2c::Bus,
    #[cfg(not(feature = "qemu-volatile"))]
    duty: Option<u8>,
}

impl Modules {
    pub const fn new() -> Self {
        Self {
            i2c: i2c::Bus::new(),
            #[cfg(not(feature = "qemu-volatile"))]
            duty: None,
        }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        match (frame.operation, frame.payload) {
            (protocol::SPI_INFO, []) => {
                out[..5].copy_from_slice(&[
                    0x10 | SPI_SCK,
                    0x10 | SPI_MOSI,
                    0x10 | SPI_MISO,
                    0x10 | SPI_CS,
                    SPI_LIMIT as u8,
                ]);
                out[5..9].copy_from_slice(&SPI_HZ.to_le_bytes());
                Some(Ok(9))
            }
            (protocol::SPI_TRANSFER, &[mode @ 0..=3, ref tx @ ..])
                if (1..=SPI_LIMIT).contains(&tx.len()) =>
            {
                Some(spi_transfer(mode, tx, &mut out[..tx.len()]).map(|()| tx.len()))
            }
            #[cfg(not(feature = "qemu-volatile"))]
            (protocol::PWM_INFO, []) => Some(Ok(self.pwm_status(out))),
            #[cfg(not(feature = "qemu-volatile"))]
            (protocol::PWM_WRITE, &[duty]) => {
                self.pwm_write(duty);
                Some(Ok(self.pwm_status(out)))
            }
            #[cfg(not(feature = "qemu-volatile"))]
            (protocol::PWM_INFO | protocol::PWM_WRITE, _) => Some(Err(3)),
            (protocol::ADC_INFO, []) => {
                out[..3].copy_from_slice(&[0x20 | ADC_PIN, 12, 2]);
                Some(Ok(3))
            }
            (protocol::ADC_READ, []) => Some(adc_read().map(|sample| {
                out[..2].copy_from_slice(&sample.to_le_bytes());
                2
            })),
            (
                protocol::SPI_INFO
                | protocol::SPI_TRANSFER
                | protocol::ADC_INFO
                | protocol::ADC_READ,
                _,
            ) => Some(Err(3)),
            _ => self.i2c.command(frame, out),
        }
    }

    #[cfg(not(feature = "qemu-volatile"))]
    fn pwm_status(&self, out: &mut [u8]) -> usize {
        let [lo, hi] = PWM_HZ.to_le_bytes();
        out[..5].copy_from_slice(&[
            0x10 | PWM_PIN,
            lo,
            hi,
            self.duty.unwrap_or(0),
            u8::from(self.duty.is_some()),
        ]);
        5
    }

    #[cfg(not(feature = "qemu-volatile"))]
    fn pwm_write(&mut self, duty: u8) {
        let compare = u32::from(duty) * PWM_PERIOD / 255;
        if self.duty.is_none() {
            enable(APB2ENR, 1 << 3);
            enable(APB1ENR, 1 << 1);
            reg_write(TIM3, 1 << 7); // ARR preload.
            reg_write(TIM3 + 0x28, super::CORE_HZ / 1_000_000 - 1);
            reg_write(TIM3 + 0x2c, PWM_PERIOD - 1);
            reg_write(TIM3 + 0x1c, (6 << 4) | (1 << 3)); // PWM mode 1, CCR3 preload.
            reg_write(TIM3 + 0x3c, compare);
            reg_write(TIM3 + 0x14, 1);
            reg_write(TIM3 + 0x20, 1 << 8); // Active-high CH3 output.
            gpio_mode(GPIOB, PWM_PIN, 0xa); // 2 MHz AF push-pull.
            reg_write(TIM3, (1 << 7) | 1);
        } else {
            reg_write(TIM3 + 0x3c, compare);
        }
        self.duty = Some(duty);
    }
}

fn enable(address: usize, bits: u32) {
    reg_write(address, reg_read(address) | bits);
    let _ = reg_read(address);
}

fn gpio_mode(port: usize, pin: u8, mode: u32) {
    let config = port + 4 * usize::from(pin / 8);
    let shift = 4 * (pin % 8);
    reg_write(
        config,
        (reg_read(config) & !(0xf << shift)) | (mode << shift),
    );
}

fn reset_spi() {
    enable(APB1RSTR, SPI2_ENABLE);
    reg_write(APB1RSTR, reg_read(APB1RSTR) & !SPI2_ENABLE);
}

fn spi_transfer(mode: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), u8> {
    enable(APB2ENR, 1 << 3);
    enable(APB1ENR, SPI2_ENABLE);
    reset_spi();
    reg_write(GPIOB + 0x10, 1 << SPI_CS);
    gpio_mode(GPIOB, SPI_CS, 0x2); // 2 MHz push-pull.
    gpio_mode(GPIOB, SPI_MISO, 0x4); // Floating input.
    gpio_mode(GPIOB, SPI_SCK, 0xa);
    gpio_mode(GPIOB, SPI_MOSI, 0xa);
    // Master, software NSS high, full duplex, 8-bit MSB-first, HSI / 8.
    reg_write(
        SPI2,
        (1 << 9) | (1 << 8) | (1 << 6) | (2 << 3) | (1 << 2) | u32::from(mode),
    );
    let clock = Clock::new();
    let started = clock.now_us();
    reg_write(GPIOB + 0x10, 1 << (SPI_CS + 16));
    let result =
        spi_transport::exchange(SPI2, tx, rx, started, spi_transport::COMMON_ERRORS, || {
            clock.now_us()
        });
    reg_write(GPIOB + 0x10, 1 << SPI_CS);
    if result.is_err() {
        reset_spi();
    } else {
        reg_write(SPI2, 0);
    }
    result
}

fn adc_read() -> Result<u16, u8> {
    enable(APB2ENR, (1 << 4) | (1 << 9)); // GPIOC and ADC1.
    gpio_mode(GPIOC, ADC_PIN, 0);
    reg_write(ADC1 + 0x04, 0);
    reg_write(ADC1 + 0x0c, 7); // Channel 10, 239.5 ADC clock cycles of acquisition.
    reg_write(ADC1 + 0x2c, 0); // One conversion in the regular sequence.
    reg_write(ADC1 + 0x34, ADC_CHANNEL);
    reg_write(ADC1, 0);
    reg_write(ADC1 + 0x08, ADC_ENABLE);
    let clock = Clock::new();
    let started = clock.now_us();
    while clock.now_us().wrapping_sub(started) < 5 {
        core::hint::spin_loop();
    }
    let wait = |address, mask, expected| {
        while reg_read(address) & mask != expected {
            if clock.now_us().wrapping_sub(started) >= 5_000 {
                return Err(protocol::ADC_CONVERSION_FAILED);
            }
        }
        Ok(())
    };
    let result = (|| {
        reg_write(ADC1 + 0x08, ADC_ENABLE | ADC_RESET_CALIBRATION);
        wait(ADC1 + 0x08, ADC_RESET_CALIBRATION, 0)?;
        reg_write(ADC1 + 0x08, ADC_ENABLE | ADC_CALIBRATE);
        wait(ADC1 + 0x08, ADC_CALIBRATE, 0)?;
        reg_write(ADC1 + 0x08, ADC_ENABLE | ADC_SOFTWARE_TRIGGER | ADC_START);
        wait(ADC1, ADC_EOC, ADC_EOC)?;
        Ok((reg_read(ADC1 + 0x4c) & 0x0fff) as u16)
    })();
    reg_write(ADC1 + 0x08, 0);
    result
}
