#[path = "font8x8.rs"]
mod font;

use nrios_core::protocol;

pub const MAX_TEXT: usize = 16;
pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 64;
const TIMEOUT_US: u32 = 300_000;

fn text(page: &mut [u8; WIDTH], bytes: &[u8], invert: bool) {
    let left = (WIDTH - bytes.len() * 8) / 2;
    for (glyph, pixels) in bytes.iter().zip(page[left..].chunks_exact_mut(8)) {
        let columns = &font::ASCII_COLUMNS[usize::from(*glyph - b' ')];
        for (pixel, &column) in pixels.iter_mut().zip(columns) {
            *pixel = if invert { !column } else { column };
        }
    }
}

pub fn show(
    first: &[u8],
    second: &[u8],
    mut send: impl FnMut(&[u8]) -> Result<(), u8>,
    now: impl Fn() -> u32,
) -> Result<usize, u8> {
    let started = now();
    let mut write = |bytes: &[u8]| {
        if now().wrapping_sub(started) >= TIMEOUT_US {
            return Err(protocol::SSD1306_TIMEOUT);
        }
        send(bytes)
    };

    // SSD1306 128x64, internal charge pump, page addressing.
    // Keep the panel off until all eight pages have been updated.
    write(&[
        0x00, 0xae, 0xd5, 0x80, 0xa8, 0x3f, 0xd3, 0x00, 0x40, 0x8d, 0x14, 0x20, 0x02, 0xa1, 0xc8,
    ])?;
    write(&[
        0x00, 0xda, 0x12, 0x81, 0x7f, 0xd9, 0xf1, 0xdb, 0x40, 0xa4, 0xa6, 0x2e,
    ])?;
    let mut pixels = [0; WIDTH];
    let mut packet = [0x40; 16];
    for page in 0..(HEIGHT / 8) {
        pixels.fill(0);
        match page {
            0 => {
                pixels.fill(0xff);
                text(&mut pixels, b"NriOS", true);
            }
            2 => text(&mut pixels, first, false),
            4 => text(&mut pixels, second, false),
            _ => {}
        }
        write(&[0x00, 0xb0 | page as u8, 0x00, 0x10])?;
        for chunk in pixels.chunks(packet.len() - 1) {
            let end = 1 + chunk.len();
            packet[1..end].copy_from_slice(chunk);
            write(&packet[..end])?;
        }
    }
    write(&[0x00, 0xaf])?;
    Ok(0)
}
