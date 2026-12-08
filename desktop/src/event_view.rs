use std::collections::VecDeque;

use nrios_core::event_stream::{self as wire, Event};

const DISPLAY_LIMIT: usize = 128;

#[derive(Clone, Copy, Default)]
pub struct Cursor {
    pub epoch: u64,
    pub sequence: u32,
}

impl Cursor {
    pub fn encode(self, proposal: u64) -> [u8; 20] {
        let mut bytes = [0; 20];
        bytes[..8].copy_from_slice(&self.epoch.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[12..].copy_from_slice(&proposal.to_le_bytes());
        bytes
    }
}

pub struct Page {
    pub cursor: Cursor,
    pub reset: bool,
    pub stopped: bool,
    pub dropped: u32,
    pub rows: Vec<Event>,
}

impl Page {
    pub fn decode(request: Cursor, bytes: &[u8]) -> Result<Self, String> {
        fn invalid() -> String {
            "Invalid application event stream page".into()
        }
        if bytes.len() < wire::HEADER_LEN || bytes[0] != wire::SCHEMA || bytes[1] & !3 != 0 {
            return Err(invalid());
        }
        let epoch = u64::from_le_bytes(bytes[2..10].try_into().unwrap());
        let oldest = u32::from_le_bytes(bytes[10..14].try_into().unwrap());
        let newest = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
        let reset = bytes[1] & 1 != 0;
        let stopped = bytes[1] & 2 != 0;
        if epoch == 0
            || stopped != (newest == u32::MAX)
            || oldest
                != if newest == 0 {
                    0
                } else {
                    newest.saturating_sub(wire::DEPTH as u32 - 1).max(1)
                }
            || reset
                != (request.epoch != 0 && (request.epoch != epoch || request.sequence > newest))
        {
            return Err(invalid());
        }
        let baseline = oldest.saturating_sub(1);
        let fresh = request.epoch == 0 || reset;
        let after = if fresh {
            baseline
        } else {
            request.sequence.max(baseline)
        };
        let dropped = if fresh {
            0
        } else {
            baseline.saturating_sub(request.sequence)
        };
        let count = (newest - after).min(wire::PAGE_ROWS as u32) as usize;
        if bytes.len() != wire::HEADER_LEN + count * wire::RECORD_LEN {
            return Err(invalid());
        }
        let rows = bytes[wire::HEADER_LEN..]
            .chunks_exact(wire::RECORD_LEN)
            .enumerate()
            .map(|(i, row)| {
                Event::decode(row)
                    .filter(|row| row.sequence == after + 1 + i as u32)
                    .ok_or_else(invalid)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            cursor: Cursor {
                epoch,
                sequence: after + count as u32,
            },
            reset,
            stopped,
            dropped,
            rows,
        })
    }
}

#[derive(Default)]
pub struct View {
    pub cursor: Cursor,
    pub lost: u64,
    pub resets: u32,
    pub filtered_id: u32,
    pub stopped: bool,
    rows: VecDeque<Event>,
}

impl View {
    pub fn accept(&mut self, page: Page) {
        if page.reset {
            self.rows.clear();
            self.lost = 0;
            self.resets = self.resets.saturating_add(1);
        }
        self.cursor = page.cursor;
        self.lost = self.lost.saturating_add(u64::from(page.dropped));
        self.stopped = page.stopped && self.cursor.sequence == u32::MAX;
        for row in page.rows {
            if self.rows.len() == DISPLAY_LIMIT {
                self.rows.pop_front();
            }
            self.rows.push_back(row);
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &Event> {
        self.rows
            .iter()
            .rev()
            .filter(|row| self.filtered_id == 0 || row.app_id == self.filtered_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wire::Ring;

    fn poll(ring: &mut Ring, cursor: Cursor, proposal: u64) -> Page {
        let mut bytes = [0; 64];
        let size = ring
            .write_page(cursor.epoch, cursor.sequence, proposal, &mut bytes)
            .unwrap();
        Page::decode(cursor, &bytes[..size]).unwrap()
    }

    #[test]
    fn filter_gap_and_reboot_recovery() {
        let mut ring = Ring::default();
        let mut view = View::default();
        for i in 1..=4 {
            ring.push(1 + i % 2, 1, i, 100 + i);
        }
        view.accept(poll(&mut ring, view.cursor, 1));
        assert_eq!(view.visible().count(), 2);
        view.filtered_id = 2;
        assert_eq!(view.visible().map(|r| r.sequence).collect::<Vec<_>>(), [1]);
        for i in 5..=34 {
            ring.push(1 + i % 2, 1, i, 100 + i);
        }
        view.accept(poll(&mut ring, view.cursor, 1));
        assert_eq!(view.lost, 16);
        let mut other = Ring::default();
        other.push(2, 3, 5, 800);
        view.accept(poll(&mut other, view.cursor, 2));
        assert_eq!(view.resets, 1);
        assert_eq!(view.lost, 0);
        assert_eq!(view.visible().map(|r| r.value).collect::<Vec<_>>(), [800]);
    }

    #[test]
    fn reject_unknown_schema_bad_sequence_and_trailing_rows() {
        let mut ring = Ring::default();
        ring.push(2, 3, 5, 800);
        let mut bytes = [0; 64];
        let n = ring.write_page(0, 0, 1, &mut bytes).unwrap();
        assert!(Page::decode(Cursor::default(), &bytes[..n + 1]).is_err());
        bytes[18] = 2;
        assert!(Page::decode(Cursor::default(), &bytes[..n]).is_err());
        bytes[18] = 1;
        bytes[0] = 9;
        assert!(Page::decode(Cursor::default(), &bytes[..n]).is_err());
    }
}
