#[path = "../../ports/common/spi_gpio.rs"]
mod transport;

use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
#[cfg(feature = "esp32c3")]
use esp_hal::peripherals::{GPIO0 as Miso, GPIO1 as Cs, GPIO6 as Sck, GPIO7 as Mosi};
#[cfg(feature = "esp32c6")]
use esp_hal::peripherals::{GPIO18 as Sck, GPIO19 as Mosi, GPIO20 as Miso, GPIO21 as Cs};
use esp_hal::time::Instant;
use nrios_core::protocol::{self, Frame};

// Wire order is SCK, MOSI, MISO, CS.
#[cfg(feature = "esp32c3")]
const PINS: [u8; 4] = [6, 7, 0, 1];
#[cfg(feature = "esp32c6")]
const PINS: [u8; 4] = [18, 19, 20, 21];
const MAX_TRANSFER: usize = 32;
const HALF_PERIOD_US: u64 = 1;
const CLOCK_LIMIT_HZ: u32 = (1_000_000 / (2 * HALF_PERIOD_US)) as u32;
const DEADLINE_US: u64 = 25_000;

struct RawPins(Sck<'static>, Mosi<'static>, Miso<'static>, Cs<'static>);

struct Pins {
    clk: Output<'static>,
    mosi: Output<'static>,
    miso: Input<'static>,
    cs: Output<'static>,
}

pub struct Bus {
    raw: Option<RawPins>,
    pins: Option<Pins>,
}

impl Bus {
    pub const fn new(
        sck: Sck<'static>,
        mosi: Mosi<'static>,
        miso: Miso<'static>,
        cs: Cs<'static>,
    ) -> Self {
        Self {
            raw: Some(RawPins(sck, mosi, miso, cs)),
            pins: None,
        }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        match (frame.operation, frame.payload) {
            (protocol::SPI_INFO, []) => {
                out[..4].copy_from_slice(&PINS);
                out[4] = MAX_TRANSFER as u8;
                out[5..9].copy_from_slice(&CLOCK_LIMIT_HZ.to_le_bytes());
                Some(Ok(9))
            }
            (protocol::SPI_TRANSFER, _) if crate::policy::SIGNED => Some(Err(13)),
            (protocol::SPI_TRANSFER, &[mode @ 0..=3, ref write @ ..])
                if (1..=MAX_TRANSFER).contains(&write.len()) =>
            {
                let read = &mut out[..write.len()];
                Some(self.exchange(mode, write, read).map(|()| read.len()))
            }
            (protocol::SPI_INFO | protocol::SPI_TRANSFER, _) => Some(Err(3)),
            _ => None,
        }
    }

    pub(crate) fn exchange(&mut self, mode: u8, write: &[u8], read: &mut [u8]) -> Result<(), u8> {
        if let Some(RawPins(clk, mosi, miso, cs)) = self.raw.take() {
            let cs = Output::new(cs, Level::High, OutputConfig::default());
            self.pins = Some(Pins {
                clk: Output::new(clk, Level::from(mode & 2 != 0), OutputConfig::default()),
                mosi: Output::new(mosi, Level::Low, OutputConfig::default()),
                miso: Input::new(miso, InputConfig::default().with_pull(Pull::Down)),
                cs,
            });
        }
        let pins = self.pins.as_mut().ok_or(protocol::SPI_BUS_ERROR)?;
        transport::exchange(
            &mut Transfer {
                pins,
                started: Instant::now(),
            },
            mode,
            write,
            read,
        )
    }
}

struct Transfer<'a> {
    pins: &'a mut Pins,
    started: Instant,
}

impl transport::Lines for Transfer<'_> {
    fn select(&mut self, selected: bool) {
        self.pins.cs.set_level(Level::from(!selected));
    }

    fn clock(&mut self, high: bool) {
        self.pins.clk.set_level(Level::from(high));
    }

    fn send(&mut self, high: bool) {
        self.pins.mosi.set_level(Level::from(high));
    }

    fn receive(&mut self) -> bool {
        self.pins.miso.is_high()
    }

    fn half_period(&mut self) -> Result<(), u8> {
        let edge = Instant::now();
        loop {
            let now = Instant::now();
            if (now - self.started).as_micros() >= DEADLINE_US {
                return Err(protocol::SPI_TIMEOUT);
            }
            if (now - edge).as_micros() >= HALF_PERIOD_US {
                return Ok(());
            }
            core::hint::spin_loop();
        }
    }
}
