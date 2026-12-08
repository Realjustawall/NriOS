#[path = "bme280.rs"]
mod bme280;
#[path = "ssd1306.rs"]
mod ssd1306;

use nrios_core::protocol::{self, Frame};

const MAX_TRANSFER: u8 = 16;

pub fn command(
    frame: &Frame<'_>,
    out: &mut [u8],
    [sda, scl]: [u8; 2],
    active: bool,
    signed: bool,
    now: impl Fn() -> u32,
    mut exchange: impl FnMut(u8, &[u8], &mut [u8]) -> Result<(), u8>,
) -> Option<Result<usize, u8>> {
    match (frame.operation, frame.payload) {
        (protocol::I2C_INFO, []) => {
            out[..5].copy_from_slice(&[sda, scl, MAX_TRANSFER, MAX_TRANSFER, u8::from(active)]);
            Some(Ok(5))
        }
        (protocol::I2C_TRANSFER, _) if signed => Some(Err(13)),
        (protocol::I2C_TRANSFER, &[address @ 0x08..=0x77, write_len, read_len, ref write @ ..])
            if write_len <= MAX_TRANSFER
                && read_len <= MAX_TRANSFER
                && usize::from(write_len) == write.len()
                && (write_len != 0 || read_len != 0) =>
        {
            let read = &mut out[..usize::from(read_len)];
            Some(exchange(address, write, read).map(|()| read.len()))
        }
        (protocol::BME280_INFO, []) => {
            out[..2].copy_from_slice(&[0x76, 0x77]);
            Some(Ok(2))
        }
        (protocol::BME280_SAMPLE, _) if signed => Some(Err(13)),
        (protocol::BME280_SAMPLE, &[address @ 0x76..=0x77]) => Some(bme280::sample(
            out,
            |write, read| exchange(address, write, read),
            &now,
        )),
        (protocol::SSD1306_INFO, []) => {
            out[..5].copy_from_slice(&[
                0x3c,
                0x3d,
                ssd1306::WIDTH as u8,
                ssd1306::HEIGHT as u8,
                ssd1306::MAX_TEXT as u8,
            ]);
            Some(Ok(5))
        }
        (protocol::SSD1306_SHOW, _) if signed => Some(Err(13)),
        (
            protocol::SSD1306_SHOW,
            &[address @ 0x3c..=0x3d, first_len, second_len, ref text @ ..],
        ) if usize::from(first_len) <= ssd1306::MAX_TEXT
            && usize::from(second_len) <= ssd1306::MAX_TEXT
            && usize::from(first_len) + usize::from(second_len) == text.len()
            && text.iter().all(|&byte| (b' '..=b'~').contains(&byte)) =>
        {
            let (first, second) = text.split_at(usize::from(first_len));
            Some(ssd1306::show(
                first,
                second,
                |command| exchange(address, command, &mut []),
                &now,
            ))
        }
        (
            protocol::I2C_INFO
            | protocol::I2C_TRANSFER
            | protocol::BME280_INFO
            | protocol::BME280_SAMPLE
            | protocol::SSD1306_INFO
            | protocol::SSD1306_SHOW,
            _,
        ) => Some(Err(3)),
        _ => None,
    }
}
