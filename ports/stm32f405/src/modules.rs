use nrios_core::protocol::{self, Frame};

use super::{SIGNED, reg_read, reg_write};

#[path = "i2c.rs"]
mod i2c;
#[path = "../../thumb/stm32_spi.rs"]
mod spi_transport;

const GPIOA: usize = 0x4002_0000;
const GPIOB: usize = 0x4002_0400;
const RCC_AHB1ENR: usize = 0x4002_3830;
const RCC_APB1ENR: usize = 0x4002_3840;
const RCC_APB2ENR: usize = 0x4002_3844;
const RCC_APB2RSTR: usize = 0x4002_3824;
const SPI1: usize = 0x4001_3000;
const SPI1_ENABLE: u32 = 1 << 12;
const SPI_ERRORS: u32 = spi_transport::COMMON_ERRORS | (1 << 8);
const SPI_LIMIT: usize = 32;
const SPI_HZ: u32 = 1_000_000;
const SPI_CS: u8 = 4;
const SPI_SCK: u8 = 5;
const SPI_MISO: u8 = 6;
const SPI_MOSI: u8 = 7;
const TIM4: usize = 0x4000_0800;
const TIM5: usize = 0x4000_0c00;
const PWM_PIN: u8 = 6;
const PWM_HZ: u16 = 1_000;
const PWM_PERIOD: u32 = 1_000;
const ADC1: usize = 0x4001_2000;
const ADC_PIN: u8 = 0;
const ADC_CHANNEL: u32 = 8;
const ADC_EOC: u32 = 1 << 1;
const ADC_OVERRUN: u32 = 1 << 5;
const ADC_ENABLE: u32 = 1;
const ADC_START: u32 = 1 << 30;

#[cfg(not(feature = "qemu-volatile"))]
const TIMER_HZ: u32 = super::CORE_HZ;
// The QEMU stm32f2xx-timer model uses a fixed clock independent of RCC.
#[cfg(feature = "qemu-modules")]
const TIMER_HZ: u32 = 1_000_000_000;
const PRESCALE_US: u32 = TIMER_HZ / 1_000_000 - 1;

pub struct Modules {
    duty: Option<u8>,
    i2c: i2c::Bus,
}

impl Modules {
    pub fn new() -> Self {
        enable(RCC_APB1ENR, 1 << 3);
        reg_write(TIM5, 0);
        reg_write(TIM5 + 0x28, PRESCALE_US);
        reg_write(TIM5 + 0x2c, u32::MAX);
        reg_write(TIM5 + 0x14, 1); // Load the prescaler and reset CNT.
        reg_write(TIM5, 1);
        Self {
            duty: None,
            i2c: i2c::Bus::new(),
        }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        match (frame.operation, frame.payload) {
            (protocol::SPI_INFO, []) => {
                out[..5].copy_from_slice(&[SPI_SCK, SPI_MOSI, SPI_MISO, SPI_CS, SPI_LIMIT as u8]);
                out[5..9].copy_from_slice(&SPI_HZ.to_le_bytes());
                Some(Ok(9))
            }
            (protocol::SPI_TRANSFER, _) if SIGNED => Some(Err(13)),
            (protocol::SPI_TRANSFER, &[mode @ 0..=3, ref tx @ ..])
                if (1..=SPI_LIMIT).contains(&tx.len()) =>
            {
                Some(spi_transfer(mode, tx, &mut out[..tx.len()]).map(|()| tx.len()))
            }
            (protocol::PWM_INFO, []) => Some(Ok(self.pwm_status(out))),
            (protocol::PWM_WRITE, _) if SIGNED => Some(Err(13)),
            (protocol::PWM_WRITE, &[duty]) => {
                self.pwm_write(duty);
                Some(Ok(self.pwm_status(out)))
            }
            (protocol::ADC_INFO, []) => {
                out[..3].copy_from_slice(&[0x10 | ADC_PIN, 12, 2]);
                Some(Ok(3))
            }
            (protocol::ADC_READ, []) => Some(adc_read().map(|sample| {
                out[..2].copy_from_slice(&sample.to_le_bytes());
                2
            })),
            (
                protocol::SPI_INFO
                | protocol::SPI_TRANSFER
                | protocol::PWM_INFO
                | protocol::PWM_WRITE
                | protocol::ADC_INFO
                | protocol::ADC_READ,
                _,
            ) => Some(Err(3)),
            _ => self.i2c.command(frame, out),
        }
    }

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

    fn pwm_write(&mut self, duty: u8) {
        let compare = u32::from(duty) * PWM_PERIOD / 255;
        if self.duty.is_none() {
            enable(RCC_AHB1ENR, 1 << 1);
            enable(RCC_APB1ENR, 1 << 2);
            reg_write(TIM4, 1 << 7); // ARR preload.
            reg_write(TIM4 + 0x28, PRESCALE_US);
            reg_write(TIM4 + 0x2c, PWM_PERIOD - 1);
            reg_write(TIM4 + 0x18, (6 << 4) | (1 << 3)); // PWM mode 1, CCR1 preload.
            reg_write(TIM4 + 0x34, compare);
            reg_write(TIM4 + 0x14, 1);
            reg_write(TIM4 + 0x20, 1); // Active-high CH1 output.
            alternate(GPIOB, PWM_PIN, 2);
            reg_write(TIM4, (1 << 7) | 1);
        } else {
            reg_write(TIM4 + 0x34, compare);
        }
        self.duty = Some(duty);
    }
}

fn now_us() -> u32 {
    reg_read(TIM5 + 0x24)
}

fn enable(address: usize, bits: u32) {
    reg_write(address, reg_read(address) | bits);
    let _ = reg_read(address);
}

fn field(address: usize, shift: u8, mask: u32, value: u32) {
    reg_write(
        address,
        (reg_read(address) & !(mask << shift)) | (value << shift),
    );
}

fn alternate(port: usize, pin: u8, function: u32) {
    field(port + 0x20, 4 * pin, 0xf, function); // These pins all use AFRL.
    field(port + 0x04, pin, 1, 0); // Push-pull.
    field(port + 0x0c, 2 * pin, 3, 0); // No pull.
    field(port + 0x08, 2 * pin, 3, 2);
    field(port, 2 * pin, 3, 2);
}

fn spi_reset() {
    reg_write(RCC_APB2RSTR, reg_read(RCC_APB2RSTR) | SPI1_ENABLE);
    let _ = reg_read(RCC_APB2RSTR);
    reg_write(RCC_APB2RSTR, reg_read(RCC_APB2RSTR) & !SPI1_ENABLE);
}

fn spi_transfer(mode: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), u8> {
    enable(RCC_APB2ENR, SPI1_ENABLE);
    spi_reset();
    reg_write(GPIOA + 0x18, 1 << SPI_CS); // Preload CS high before enabling its output.
    field(GPIOA + 0x04, SPI_CS, 1, 0);
    field(GPIOA + 0x0c, 2 * SPI_CS, 3, 0);
    field(GPIOA, 2 * SPI_CS, 3, 1);
    for pin in [SPI_SCK, SPI_MISO, SPI_MOSI] {
        alternate(GPIOA, pin, 5);
    }
    // Master, software NSS high, full duplex, 8-bit MSB-first, HSI / 16.
    reg_write(
        SPI1,
        (1 << 9) | (1 << 8) | (1 << 6) | (3 << 3) | (1 << 2) | u32::from(mode),
    );
    let start = now_us();
    reg_write(GPIOA + 0x18, 1 << (SPI_CS + 16));
    let result = spi_transport::exchange(SPI1, tx, rx, start, SPI_ERRORS, now_us);
    reg_write(GPIOA + 0x18, 1 << SPI_CS);
    if result.is_err() {
        spi_reset();
    } else {
        reg_write(SPI1, 0);
    }
    result
}

fn adc_read() -> Result<u16, u8> {
    enable(RCC_AHB1ENR, 1 << 1);
    enable(RCC_APB2ENR, 1 << 8);
    field(GPIOB + 0x0c, 2 * ADC_PIN, 3, 0);
    field(GPIOB, 2 * ADC_PIN, 3, 3); // Analog pin mode.
    reg_write(ADC1 + 0x04, 0); // 12-bit, one regular conversion.
    reg_write(ADC1 + 0x10, 4 << (3 * ADC_CHANNEL)); // 84-clock sampling window.
    reg_write(ADC1 + 0x2c, 0);
    reg_write(ADC1 + 0x34, ADC_CHANNEL);
    reg_write(ADC1, 0);
    reg_write(ADC1 + 0x08, ADC_ENABLE);
    let start = now_us();
    while now_us().wrapping_sub(start) < 5 {
        core::hint::spin_loop();
    }
    reg_write(ADC1 + 0x08, ADC_ENABLE | ADC_START);
    let result = loop {
        let status = reg_read(ADC1);
        if status & ADC_OVERRUN != 0 || now_us().wrapping_sub(start) >= 1_000 {
            break Err(protocol::ADC_CONVERSION_FAILED);
        }
        if status & ADC_EOC != 0 {
            break Ok((reg_read(ADC1 + 0x4c) & 0x0fff) as u16);
        }
    };
    reg_write(ADC1 + 0x08, 0);
    result
}
