#[path = "../../ports/common/spi_gpio.rs"]
mod transport;

use transport::{Lines, exchange};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Select(bool),
    Clock(bool),
    Send(bool),
    Receive,
    Delay,
}

struct Wire {
    events: Vec<Event>,
    target: std::vec::IntoIter<bool>,
    deadline_after: Option<usize>,
    delays: usize,
}

impl Wire {
    fn new(bytes: &[u8]) -> Self {
        let target = bytes
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |bit| byte & (1 << bit) != 0))
            .collect::<Vec<_>>()
            .into_iter();
        Self {
            events: Vec::new(),
            target,
            deadline_after: None,
            delays: 0,
        }
    }
}

impl Lines for Wire {
    fn select(&mut self, selected: bool) {
        self.events.push(Event::Select(selected));
    }

    fn clock(&mut self, high: bool) {
        self.events.push(Event::Clock(high));
    }

    fn send(&mut self, high: bool) {
        self.events.push(Event::Send(high));
    }

    fn receive(&mut self) -> bool {
        self.events.push(Event::Receive);
        self.target.next().unwrap()
    }

    fn half_period(&mut self) -> Result<(), u8> {
        self.events.push(Event::Delay);
        self.delays += 1;
        if self.deadline_after == Some(self.delays) {
            Err(20)
        } else {
            Ok(())
        }
    }
}

#[test]
fn spi_modes_shift_msb_first_and_keep_select_asserted_across_bytes() {
    let tx = [0x9f, 0x21];
    for mode in 0..=3 {
        let mut wire = Wire::new(&[0xba, 0x16]);
        let mut rx = [0; 2];
        assert_eq!(exchange(&mut wire, mode, &tx, &mut rx), Ok(()));
        assert_eq!(rx, [0xba, 0x16]);
        assert_eq!(wire.target.len(), 0);
        let idle = mode & 2 != 0;
        let mut expected = vec![Event::Clock(idle), Event::Select(true), Event::Delay];
        for byte in tx {
            for bit in (0..8).rev() {
                let send = Event::Send(byte & (1 << bit) != 0);
                let phase = if mode & 1 == 0 {
                    [
                        send,
                        Event::Delay,
                        Event::Clock(!idle),
                        Event::Delay,
                        Event::Receive,
                        Event::Clock(idle),
                    ]
                } else {
                    [
                        Event::Clock(!idle),
                        send,
                        Event::Delay,
                        Event::Clock(idle),
                        Event::Delay,
                        Event::Receive,
                    ]
                };
                expected.extend(phase);
            }
        }
        expected.extend([
            Event::Delay,
            Event::Select(false),
            Event::Clock(idle),
            Event::Send(false),
        ]);
        assert_eq!(wire.events, expected, "mode {mode}");
    }
}

#[test]
fn spi_timeout_deselects_before_restoring_the_idle_clock() {
    let mut wire = Wire::new(&[0x80]);
    wire.deadline_after = Some(3);
    let mut result = [0];
    assert_eq!(exchange(&mut wire, 2, &[0xff], &mut result), Err(20));
    assert_eq!(wire.target.len(), 8);
    assert_eq!(
        wire.events[wire.events.len() - 3..],
        [Event::Select(false), Event::Clock(true), Event::Send(false)]
    );
}
