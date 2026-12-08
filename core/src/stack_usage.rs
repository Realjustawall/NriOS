//! Sampled stack-pointer telemetry; never reads task stack contents.
use crate::{le16, le32};

pub const SCHEMA: u8 = 1;
pub const HEADER_LEN: usize = 2;
pub const ROW_LEN: usize = 14;
pub const MAX_ROWS: usize = 2;
const NOT_SAMPLED: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Observation {
    pub peak: Option<u16>,
    pub outside: bool,
}

impl Observation {
    pub fn sample(&mut self, top: u32, capacity: u16, sp: u32) {
        match top.checked_sub(sp) {
            Some(depth) if depth <= u32::from(capacity) => {
                self.peak = Some(self.peak.map_or(depth as u16, |old| old.max(depth as u16)));
            }
            _ => self.outside = true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: u32,
    pub version: u32,
    pub paused: bool,
    pub slot_bytes: u16,
    pub observation: Observation,
}

impl Row {
    pub fn encode(self) -> [u8; ROW_LEN] {
        let mut bytes = [0; ROW_LEN];
        bytes[..4].copy_from_slice(&self.id.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.version.to_le_bytes());
        bytes[8] = u8::from(self.paused);
        bytes[9] = u8::from(self.observation.outside);
        bytes[10..12].copy_from_slice(&self.slot_bytes.to_le_bytes());
        bytes[12..].copy_from_slice(&self.observation.peak.unwrap_or(NOT_SAMPLED).to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8], maximum: u16) -> Option<Self> {
        if bytes.len() != ROW_LEN || bytes[8] > 1 || bytes[9] > 1 {
            return None;
        }
        let id = le32(bytes, 0);
        let version = le32(bytes, 4);
        let slot_bytes = le16(bytes, 10);
        let peak = le16(bytes, 12);
        if id == 0
            || version == 0
            || slot_bytes == 0
            || slot_bytes > maximum
            || !slot_bytes.is_multiple_of(16)
            || (peak != NOT_SAMPLED && peak > slot_bytes)
        {
            return None;
        }
        Some(Self {
            id,
            version,
            paused: bytes[8] != 0,
            slot_bytes,
            observation: Observation {
                peak: (peak != NOT_SAMPLED).then_some(peak),
                outside: bytes[9] != 0,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_distinguishes_none_zero_peak_and_outside() {
        let mut usage = Observation::default();
        usage.sample(4096, 2048, 4097);
        assert_eq!(
            usage,
            Observation {
                peak: None,
                outside: true
            }
        );
        usage.sample(4096, 2048, 4096);
        assert_eq!(usage.peak, Some(0));
        usage.sample(4096, 2048, 4000);
        usage.sample(4096, 2048, 4064);
        usage.sample(4096, 2048, 2047);
        assert_eq!(
            usage,
            Observation {
                peak: Some(96),
                outside: true
            }
        );
        usage.sample(4096, 2048, 2048);
        assert_eq!(usage.peak, Some(2048));
    }

    #[test]
    fn row_rejects_bad_depth_flags_and_size() {
        let row = Row {
            id: 21,
            version: 3,
            paused: true,
            slot_bytes: 2048,
            observation: Observation::default(),
        };
        let mut bytes = row.encode();
        assert_eq!(Row::decode(&bytes, 2048), Some(row));
        assert!(Row::decode(&bytes, 1024).is_none());
        bytes[9] = 2;
        assert!(Row::decode(&bytes, 2048).is_none());
        bytes[9] = 1;
        bytes[12..].copy_from_slice(&2049u16.to_le_bytes());
        assert!(Row::decode(&bytes, 2048).is_none());
    }
}
