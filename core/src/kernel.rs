//! Bounded policies that can be tested independently of a hardware context switch.

pub const MIN_WEIGHT: u8 = 1;
pub const MAX_WEIGHT: u8 = 4;
pub const MAILBOX_CAPACITY: usize = 4;

pub const fn valid_weight(weight: u8) -> bool {
    weight >= MIN_WEIGHT && weight <= MAX_WEIGHT
}

/// Weighted round-robin. Zero in the input denotes an inactive slot.
#[derive(Default)]
pub struct RunQueue {
    cursor: usize,
    used: u8,
}

impl RunQueue {
    pub fn dispatch<const N: usize>(&mut self, weights: [u8; N]) -> Option<usize> {
        for _ in 0..N {
            let at = self.cursor % N;
            let quota = weights[at].min(MAX_WEIGHT);
            if quota > self.used {
                self.used += 1;
                if self.used == quota {
                    self.advance::<N>();
                }
                return Some(at);
            }
            self.advance::<N>();
        }
        None
    }

    pub fn yield_after<const N: usize>(&mut self, slot: usize) {
        if N != 0 {
            self.cursor = (slot % N + 1) % N;
            self.used = 0;
        }
    }

    fn advance<const N: usize>(&mut self) {
        self.cursor = (self.cursor + 1) % N;
        self.used = 0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    pub sender: u32,
    pub value: u32,
}

/// Single-hart kernel FIFO. No allocation, locks, or application pointers.
pub struct Mailbox {
    entries: [Message; MAILBOX_CAPACITY],
    next: usize,
    len: usize,
}

impl Mailbox {
    pub const fn new() -> Self {
        Self {
            entries: [Message {
                sender: 0,
                value: 0,
            }; MAILBOX_CAPACITY],
            next: 0,
            len: 0,
        }
    }

    pub fn send(&mut self, message: Message) -> bool {
        if self.len == MAILBOX_CAPACITY {
            return false;
        }
        self.entries[(self.next + self.len) % MAILBOX_CAPACITY] = message;
        self.len += 1;
        true
    }

    pub fn receive(&mut self) -> Option<Message> {
        if self.len == 0 {
            return None;
        }
        let message = self.entries[self.next];
        self.next = (self.next + 1) % MAILBOX_CAPACITY;
        self.len -= 1;
        Some(message)
    }
}

impl Default for Mailbox {
    fn default() -> Self {
        Self::new()
    }
}

pub const MAX_RESTARTS: u8 = 3;

#[derive(Clone, Copy, Default)]
pub struct RestartBudget {
    limit: u8,
    used: u8,
}

impl RestartBudget {
    pub const fn disabled() -> Self {
        Self { limit: 0, used: 0 }
    }

    pub const fn new(limit: u8) -> Option<Self> {
        if limit > MAX_RESTARTS {
            None
        } else {
            Some(Self { limit, used: 0 })
        }
    }

    pub fn available(self) -> bool {
        self.used < self.limit
    }

    pub fn consume(&mut self) {
        if self.available() {
            self.used += 1;
        }
    }

    pub fn counts(self) -> (u8, u8) {
        (self.limit, self.used)
    }
}

use crate::protocol::CrashRecord;
pub const CRASH_HISTORY_DEPTH: usize = 3;

#[derive(Default)]
pub struct CrashHistory {
    records: [CrashRecord; CRASH_HISTORY_DEPTH],
    next: usize,
    len: usize,
    sequence: u32,
}

impl CrashHistory {
    pub fn record(&mut self, mut record: CrashRecord) {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        record.sequence = self.sequence;
        self.records[self.next] = record;
        self.next = (self.next + 1) % CRASH_HISTORY_DEPTH;
        self.len = (self.len + 1).min(CRASH_HISTORY_DEPTH);
    }

    pub fn newest(&self) -> impl Iterator<Item = CrashRecord> + '_ {
        (0..self.len)
            .map(|i| self.records[(self.next + CRASH_HISTORY_DEPTH - 1 - i) % CRASH_HISTORY_DEPTH])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_budget_is_opt_in_and_cannot_exceed_its_limit() {
        assert!(RestartBudget::new(MAX_RESTARTS + 1).is_none());
        assert!(!RestartBudget::disabled().available());
        let mut budget = RestartBudget::new(2).unwrap();
        for used in 0..2 {
            assert!(budget.available());
            assert_eq!(budget.counts(), (2, used));
            budget.consume();
        }
        assert!(!budget.available());
        budget.consume();
        assert_eq!(budget.counts(), (2, 2));
    }

    #[test]
    fn crash_history_evicts_oldest_and_preserves_wire_records() {
        let mut history = CrashHistory::default();
        assert_eq!(history.newest().count(), 0);
        for id in 1..=4 {
            history.record(CrashRecord {
                app_id: id,
                cause: 2,
                kind: 4,
                ..Default::default()
            });
        }
        assert!(
            history
                .newest()
                .map(|record| {
                    assert_eq!(CrashRecord::decode(&record.encode()), Some(record));
                    (record.sequence, record.app_id)
                })
                .eq([(4, 4), (3, 3), (2, 2)])
        );
    }

    #[test]
    fn default_weights_keep_round_robin_and_idle_returns_none() {
        let mut queue = RunQueue::default();
        assert_eq!(queue.dispatch([0, 0]), None);
        for at in [0, 1, 0, 1] {
            assert_eq!(queue.dispatch([1, 1]), Some(at));
        }
    }

    #[test]
    fn low_priority_peer_is_not_starved_and_blocked_slots_are_skipped() {
        let mut queue = RunQueue::default();
        for at in [0, 0, 0, 0, 1, 0, 0, 0, 0, 1] {
            assert_eq!(queue.dispatch([4, 1]), Some(at));
        }
        assert_eq!(queue.dispatch([4, 1]), Some(0));
        assert_eq!(queue.dispatch([0, 1]), Some(1));
        assert_eq!(queue.dispatch([0, 1]), Some(1));
        assert!(!valid_weight(0) && !valid_weight(5) && valid_weight(4));
    }

    #[test]
    fn mailbox_rejects_overflow_and_wraps_in_fifo_order() {
        let mut mailbox = Mailbox::new();
        let entry = |value| Message { sender: 19, value };
        assert_eq!(mailbox.receive(), None);
        for value in 0..MAILBOX_CAPACITY as u32 {
            assert!(mailbox.send(entry(value)));
        }
        assert!(!mailbox.send(entry(99)));
        assert_eq!(mailbox.receive(), Some(entry(0)));
        assert!(mailbox.send(entry(5)));
        for value in [1, 2, 3, 5] {
            assert_eq!(mailbox.receive(), Some(entry(value)));
        }
        assert_eq!(mailbox.receive(), None);
    }
}
