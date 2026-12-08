#[path = "../../ports/common/i2c_service.rs"]
mod service;

use esp_hal::Blocking;
use esp_hal::i2c::master::{Config, Error, I2c, SoftwareTimeout};
use esp_hal::peripherals::I2C0;
#[cfg(feature = "esp32c3")]
use esp_hal::peripherals::{GPIO4 as Sda, GPIO5 as Scl};
#[cfg(feature = "esp32c6")]
use esp_hal::peripherals::{GPIO6 as Sda, GPIO7 as Scl};
use esp_hal::time::{Duration, Instant};
use nrios_core::protocol::{self, Frame};

#[cfg(feature = "esp32c3")]
const PINS: [u8; 2] = [4, 5];
#[cfg(feature = "esp32c6")]
const PINS: [u8; 2] = [6, 7];

pub struct Bus {
    pins: Option<(I2C0<'static>, Sda<'static>, Scl<'static>)>,
    driver: Option<I2c<'static, Blocking>>,
}

impl Bus {
    pub fn new(i2c: I2C0<'static>, sda: Sda<'static>, scl: Scl<'static>) -> Self {
        Self {
            pins: Some((i2c, sda, scl)),
            driver: None,
        }
    }

    pub fn command(
        &mut self,
        frame: &Frame<'_>,
        out: &mut [u8],
        mut between_packets: impl FnMut(),
    ) -> Option<Result<usize, u8>> {
        let module = matches!(
            frame.operation,
            protocol::BME280_SAMPLE | protocol::SSD1306_SHOW
        );
        service::command(
            frame,
            out,
            PINS,
            self.driver.is_some(),
            crate::policy::SIGNED,
            || Instant::now().duration_since_epoch().as_micros() as u32,
            |address, write, read| {
                self.exchange(address, write, read)?;
                if module {
                    between_packets();
                }
                Ok(())
            },
        )
    }

    pub(crate) fn exchange(&mut self, address: u8, write: &[u8], read: &mut [u8]) -> Result<(), u8> {
        if self.driver.is_none()
            && let Some((i2c, sda, scl)) = self.pins.take()
        {
            let config = Config::default()
                .with_software_timeout(SoftwareTimeout::Transaction(Duration::from_millis(12)));
            self.driver = Some(
                I2c::new(i2c, config)
                    .map_err(|_| 15u8)?
                    .with_sda(sda)
                    .with_scl(scl),
            );
        }
        let driver = self.driver.as_mut().ok_or(15u8)?;
        match (write.is_empty(), read.is_empty()) {
            (false, true) => driver.write(address, write),
            (true, false) => driver.read(address, read),
            (false, false) => driver.write_read(address, write, read),
            (true, true) => return Err(3),
        }
        .map_err(|error| match error {
            Error::AcknowledgeCheckFailed(_) => 16u8,
            Error::Timeout => 17u8,
            _ => 15u8,
        })
    }
}
