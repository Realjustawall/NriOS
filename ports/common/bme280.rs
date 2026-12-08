use nrios_core::protocol;

const STATUS: [u8; 1] = [0xf3];
const NVM_COPY: u8 = 1;
const MEASURING: u8 = 1 << 3;

pub fn sample(
    out: &mut [u8],
    mut transfer: impl FnMut(&[u8], &mut [u8]) -> Result<(), u8>,
    now: impl Fn() -> u32,
) -> Result<usize, u8> {
    let mut byte = [0];
    transfer(&[0xd0], &mut byte)?;
    if byte[0] != 0x60 {
        return Err(protocol::BME280_CHIP_ID);
    }
    wait_ready(&mut transfer, &now, NVM_COPY, 0)?;
    // Stop any previous continuous measurements before writing settings.
    transfer(&[0xf4, 0], &mut [])?;
    wait_ready(&mut transfer, &now, MEASURING, 0)?;

    let mut coefficients = [0; 26];
    let mut humidity = [0; 7];
    transfer(&[0x88], &mut coefficients[..16])?;
    transfer(&[0x98], &mut coefficients[16..])?;
    transfer(&[0xe1], &mut humidity)?;
    if coefficients.iter().all(|&byte| byte == 0xff)
        || coefficient(&coefficients, 0) == 0
        || coefficient(&coefficients, 6) == 0
    {
        return Err(protocol::BME280_INVALID_DATA);
    }

    transfer(&[0xf5, 0], &mut [])?; // Filter off, SPI three-wire disabled.
    transfer(&[0xf2, 1], &mut [])?; // Humidity oversampling ×1.
    transfer(&[0xf4, 0x25], &mut [])?; // Temperature and pressure ×1, forced mode.
    // The ×1 conversion can take 9.3 ms. Allow time for it to start and
    // complete before relying on the measuring flag.
    wait_ready(&mut transfer, &now, MEASURING | NVM_COPY, 10_000)?;

    let mut raw = [0; 8];
    transfer(&[0xf7], &mut raw)?;
    let pressure = raw20(&raw[..3]);
    let temperature = raw20(&raw[3..6]);
    let humidity_raw = u16::from_be_bytes([raw[6], raw[7]]);
    if pressure == 0x80000 || temperature == 0x80000 || humidity_raw == 0x8000 {
        return Err(protocol::BME280_INVALID_DATA);
    }

    let delta = (temperature >> 4) - coefficient(&coefficients, 0);
    let fine = (((temperature >> 3) - 2 * coefficient(&coefficients, 0))
        * signed(&coefficients, 2))
        / 2048
        + ((delta * delta / 4096) * signed(&coefficients, 4)) / 16384;
    let centi_c = (fine * 5 + 128) >> 8;
    if !(-4000..=8500).contains(&centi_c) {
        return Err(protocol::BME280_INVALID_DATA);
    }
    let pascals = pressure_pa(pressure, fine, &coefficients)?;
    let humidity_milli = humidity_milli_percent(humidity_raw, fine, coefficients[25], &humidity);
    if !(30_000..=110_000).contains(&pascals) {
        return Err(protocol::BME280_INVALID_DATA);
    }
    out[..4].copy_from_slice(&(centi_c as i32).to_le_bytes());
    out[4..8].copy_from_slice(&(pascals as u32).to_le_bytes());
    out[8..12].copy_from_slice(&humidity_milli.to_le_bytes());
    Ok(12)
}

fn wait_ready(
    transfer: &mut impl FnMut(&[u8], &mut [u8]) -> Result<(), u8>,
    now: &impl Fn() -> u32,
    status_mask: u8,
    settle_us: u32,
) -> Result<(), u8> {
    let started = now();
    while now().wrapping_sub(started) < settle_us {
        core::hint::spin_loop();
    }
    let mut status = [0];
    loop {
        transfer(&STATUS, &mut status)?;
        if status[0] & status_mask == 0 {
            return Ok(());
        }
        if now().wrapping_sub(started) >= 20_000 {
            return Err(protocol::BME280_TIMEOUT);
        }
    }
}

fn raw20(raw: &[u8]) -> i64 {
    (i64::from(raw[0]) << 12) | (i64::from(raw[1]) << 4) | (i64::from(raw[2]) >> 4)
}

fn coefficient(bytes: &[u8], index: usize) -> i64 {
    i64::from(u16::from_le_bytes([bytes[index], bytes[index + 1]]))
}

fn signed(bytes: &[u8], index: usize) -> i64 {
    i64::from(i16::from_le_bytes([bytes[index], bytes[index + 1]]))
}

fn signed12(value: u16) -> i64 {
    i64::from(((value << 4) as i16) >> 4)
}

// Bosch BME280 datasheet integer compensation. Use widened intermediates
// because arbitrary calibration bytes can produce a very small divisor.
fn pressure_pa(raw: i64, fine: i64, calibration: &[u8; 26]) -> Result<i128, u8> {
    let p = |index| i128::from(signed(calibration, index));
    let delta = i128::from(fine - 128_000);
    let offset = delta * delta * p(16) + ((delta * p(14)) << 17) + (p(12) << 35);
    let gain = ((delta * delta * p(10)) >> 8) + ((delta * p(8)) << 12);
    let divisor = (((1i128 << 47) + gain) * i128::from(coefficient(calibration, 6))) >> 33;
    if divisor <= 0 {
        return Err(protocol::BME280_INVALID_DATA);
    }
    let linear = (((i128::from(1_048_576 - raw) << 31) - offset) * 3125) / divisor;
    let correction = (p(22) * (linear >> 13) * (linear >> 13)) >> 25;
    let scaled = ((linear + correction + ((p(20) * linear) >> 19)) >> 8) + (p(18) << 4);
    Ok((scaled + 128) >> 8)
}

fn humidity_milli_percent(raw: u16, fine: i64, h1: u8, h: &[u8; 7]) -> u32 {
    let h4 = signed12((u16::from(h[3]) << 4) | u16::from(h[4] & 15));
    let h5 = signed12((u16::from(h[5]) << 4) | u16::from(h[4] >> 4));
    let delta = fine - 76_800;
    let reading = ((i64::from(raw) << 14) - (h4 << 20) - h5 * delta + 16_384) >> 15;
    let correction = (delta * i64::from(h[6] as i8)) >> 10;
    let sensitivity =
        ((correction * (((delta * i64::from(h[2])) >> 11) + 32_768)) >> 10) + 2_097_152;
    let combined = reading * ((sensitivity * signed(h, 0) + 8192) >> 14);
    let squared = (combined >> 15) * (combined >> 15);
    let compensated = combined - (((squared >> 7) * i64::from(h1)) >> 4);
    let q10 = (compensated.clamp(0, 419_430_400) >> 12) as u32;
    (q10 * 1000 + 512) / 1024
}
