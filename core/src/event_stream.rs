//! Bounded, boot-local numeric diagnostics; this is not an application data store.
use crate::le32;

pub const DEPTH: usize = 16;
pub const RECORD_LEN: usize = 20;
pub const HEADER_LEN: usize = 18;
pub const PAGE_ROWS: usize = 2;
pub const SCHEMA: u8 = 1;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Event {
    pub sequence: u32,
    pub app_id: u32,
    pub version: u32,
    pub uptime_ms: u32,
    pub value: u32,
}

impl Event {
    pub fn encode(self) -> [u8; RECORD_LEN] {
        let mut bytes = [0; RECORD_LEN];
        for (i, value) in [
            self.sequence,
            self.app_id,
            self.version,
            self.uptime_ms,
            self.value,
        ]
        .into_iter()
        .enumerate()
        {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != RECORD_LEN || le32(bytes, 0) == 0 || le32(bytes, 4) == 0 {
            return None;
        }
        Some(Self {
            sequence: le32(bytes, 0),
            app_id: le32(bytes, 4),
            version: le32(bytes, 8),
            uptime_ms: le32(bytes, 12),
            value: le32(bytes, 16),
        })
    }
}

#[derive(Default)]
pub struct Ring {
    entries: [Event; DEPTH],
    newest: u32,
    epoch: u64,
}

impl Ring {
    pub fn push(&mut self, app_id: u32, version: u32, uptime_ms: u32, value: u32) {
        let Some(sequence) = self.newest.checked_add(1) else {
            return;
        };
        if app_id == 0 {
            return;
        }
        self.entries[((sequence - 1) % DEPTH as u32) as usize] = Event {
            sequence,
            app_id,
            version,
            uptime_ms,
            value,
        };
        self.newest = sequence;
    }

    /// The caller provides enough storage for the fixed header and two rows.
    pub fn write_page(
        &mut self,
        epoch: u64,
        cursor: u32,
        proposal: u64,
        out: &mut [u8],
    ) -> Option<usize> {
        if out.len() < HEADER_LEN + PAGE_ROWS * RECORD_LEN
            || proposal == 0
            || (epoch == 0 && cursor != 0)
        {
            return None;
        }
        // Some SoCs and simulators have no useful early boot entropy. The
        // first poll labels this boot's in-memory ring with a fresh host nonce.
        // Later clients cannot replace it, and no flash or device config changes.
        if self.epoch == 0 {
            self.epoch = proposal;
        }
        let reset = epoch != 0 && (epoch != self.epoch || cursor > self.newest);
        let oldest = if self.newest == 0 {
            0
        } else {
            self.newest.saturating_sub(DEPTH as u32 - 1).max(1)
        };
        let baseline = oldest.saturating_sub(1);
        let after = if reset || epoch == 0 {
            baseline
        } else {
            cursor.max(baseline)
        };
        let count = (self.newest - after).min(PAGE_ROWS as u32);
        out[0] = SCHEMA;
        out[1] = u8::from(reset) | (u8::from(self.newest == u32::MAX) << 1);
        out[2..10].copy_from_slice(&self.epoch.to_le_bytes());
        out[10..14].copy_from_slice(&oldest.to_le_bytes());
        out[14..18].copy_from_slice(&self.newest.to_le_bytes());
        for i in 0..count {
            let at = HEADER_LEN + i as usize * RECORD_LEN;
            let index = ((after + i) % DEPTH as u32) as usize;
            out[at..at + RECORD_LEN].copy_from_slice(&self.entries[index].encode());
        }
        Some(HEADER_LEN + count as usize * RECORD_LEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_rolling_pages_and_stale_boot_requests() {
        let mut ring = Ring::default();
        let mut out = [0; HEADER_LEN + PAGE_ROWS * RECORD_LEN];
        assert_eq!(ring.write_page(0, 0, 72, &mut out), Some(HEADER_LEN));
        assert_eq!(ring.write_page(0, 1, 73, &mut out), None);
        for i in 1..=21 {
            ring.push(1 + i % 2, 3, 10 * i, i + 700);
        }
        assert_eq!(ring.write_page(72, 1, 74, &mut out), Some(out.len()));
        assert_eq!((le32(&out, 10), le32(&out, 14)), (6, 21));
        let first = Event::decode(&out[18..38]).unwrap();
        assert_eq!(
            (
                first.sequence,
                first.app_id,
                first.version,
                first.uptime_ms,
                first.value
            ),
            (6, 1, 3, 60, 706)
        );
        assert_eq!(ring.write_page(23, 100, 74, &mut out), Some(out.len()));
        assert_eq!(out[1], 1);
        assert_eq!(Event::decode(&out[18..38]).unwrap().sequence, 6);
        assert_eq!(ring.write_page(72, 21, 74, &mut out), Some(HEADER_LEN));
        ring.newest = u32::MAX - 1;
        ring.push(1, 1, 1, 1);
        ring.push(1, 1, 1, 2);
        assert_eq!(
            ring.write_page(72, u32::MAX - 1, 74, &mut out),
            Some(HEADER_LEN + RECORD_LEN)
        );
        assert_eq!(out[1], 2);
        assert_eq!(Event::decode(&out[18..38]).unwrap().value, 1);
    }
}
