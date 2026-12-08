#![no_std]

pub mod app_data;
pub mod autostart;
pub mod ecm;
pub mod event_stream;
pub mod fault_log;
pub mod tmp102_profile;
pub mod gpio;
pub mod i2c_modules;
pub mod kernel;
pub mod module_settings;
pub mod package;
pub mod protocol;
pub mod resources;
pub mod stack_usage;
pub mod store;

pub fn crc32(bytes: &[u8]) -> u32 {
    crc32_parts([bytes])
}

pub(crate) fn crc32_parts<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u32 {
    crc32_bytes(parts.into_iter().flatten().copied())
}

pub fn crc32_bytes(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let polynomial = 0xedb8_8320 & 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ polynomial;
        }
    }
    !crc
}

pub(crate) fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub(crate) fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
