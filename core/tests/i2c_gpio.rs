use std::{cell::Cell, collections::VecDeque};

use nrios_core::protocol::{self, Frame};

#[path = "../../ports/common/i2c_service.rs"]
mod service;
#[path = "../../ports/common/i2c_gpio.rs"]
mod transport;

use transport::{Lines, exchange};

struct Wire {
    time: u32,
    scl: bool,
    sda: bool,
    raised_at: u32,
    stretch_us: u32,
    stalled_clock: bool,
    starts: usize,
    stops: usize,
    samples: VecDeque<(bool, bool)>,
}

impl Wire {
    fn new() -> Self {
        Self {
            time: 0,
            scl: true,
            sda: true,
            raised_at: 0,
            stretch_us: 0,
            stalled_clock: false,
            starts: 0,
            stops: 0,
            samples: VecDeque::new(),
        }
    }

    fn observe(&mut self, controller_release: bool, peer_release: bool) {
        self.samples.push_back((controller_release, peer_release));
    }

    fn address_or_data(&mut self, byte: u8, acknowledged: bool) {
        for bit in (0..8).rev() {
            self.observe(byte & (1 << bit) != 0, true);
        }
        self.observe(true, !acknowledged);
    }

    fn response_byte(&mut self, byte: u8, last: bool) {
        for bit in (0..8).rev() {
            self.observe(true, byte & (1 << bit) != 0);
        }
        self.observe(last, true);
    }

    fn sensor_transaction(&mut self, write: &[u8], reply: &[u8]) {
        self.observe(true, true);
        self.address_or_data(0xec, true);
        for &byte in write {
            self.address_or_data(byte, true);
        }
        if !reply.is_empty() {
            self.observe(true, true);
            self.address_or_data(0xed, true);
            for (index, &byte) in reply.iter().enumerate() {
                self.response_byte(byte, index + 1 == reply.len());
            }
        }
        self.observe(true, true);
    }

    fn finished(&self, starts: usize, stops: usize) {
        assert!(self.samples.is_empty());
        assert_eq!((self.starts, self.stops), (starts, stops));
        assert!(self.sda && self.scl, "controller must release both lines");
    }
}

impl Lines for Wire {
    fn set_scl(&mut self, release: bool) {
        if release && !self.scl {
            self.raised_at = self.time;
        } else if !release && self.scl {
            assert!(self.scl(), "controller must wait through clock stretching");
        }
        self.scl = release;
    }

    fn set_sda(&mut self, release: bool) {
        if self.scl() && self.sda != release {
            if release {
                self.stops += 1;
            } else {
                self.starts += 1;
            }
        }
        self.sda = release;
    }

    fn scl(&mut self) -> bool {
        self.scl && !self.stalled_clock && self.time.wrapping_sub(self.raised_at) >= self.stretch_us
    }

    fn sda(&mut self) -> bool {
        assert!(self.scl(), "sampled SDA during a low clock phase");
        let (controller_release, peer_release) = self.samples.pop_front().unwrap();
        assert_eq!(self.sda, controller_release);
        self.sda && peer_release
    }

    fn now_us(&mut self) -> u32 {
        self.time = self.time.wrapping_add(1);
        self.time
    }
}

#[test]
fn repeated_start_reads_bytes_and_honors_clock_stretch_across_timer_wrap() {
    let mut wire = Wire::new();
    wire.time = u32::MAX - 150;
    wire.stretch_us = 32;
    wire.observe(true, true);
    wire.address_or_data(0xec, true);
    wire.address_or_data(0xd0, true);
    wire.observe(true, true);
    wire.address_or_data(0xed, true);
    wire.response_byte(0x60, false);
    wire.response_byte(0xa5, true);
    wire.observe(true, true);
    let mut reply = [0; 2];
    assert_eq!(exchange(&mut wire, 0x76, &[0xd0], &mut reply), Ok(()));
    assert_eq!(reply, [0x60, 0xa5]);
    assert!(wire.time < 25_000);
    wire.finished(2, 1);
}

#[test]
fn missing_ack_stops_cleanly_and_the_next_read_only_transaction_succeeds() {
    let mut wire = Wire::new();
    wire.observe(true, true);
    wire.address_or_data(0x78, false);
    wire.observe(true, true);
    assert_eq!(exchange(&mut wire, 0x3c, &[0xae], &mut []), Err(16));
    wire.finished(1, 1);

    wire.observe(true, true);
    wire.address_or_data(0x79, true);
    wire.response_byte(0x7f, true);
    wire.observe(true, true);
    let mut reply = [0];
    assert_eq!(exchange(&mut wire, 0x3c, &[], &mut reply), Ok(()));
    assert_eq!(reply, [0x7f]);
    wire.finished(2, 2);
}

#[test]
fn busy_bus_arbitration_loss_and_stalled_clock_leave_lines_released() {
    let mut wire = Wire::new();
    wire.observe(true, false);
    assert_eq!(exchange(&mut wire, 0x76, &[0xd0], &mut []), Err(15));
    wire.finished(0, 0);

    wire.observe(true, true);
    wire.observe(true, false); // External device owns SDA on the first address bit.
    assert_eq!(exchange(&mut wire, 0x76, &[0xd0], &mut []), Err(15));
    wire.finished(1, 0);

    wire.stalled_clock = true;
    let started = wire.time;
    assert_eq!(exchange(&mut wire, 0x76, &[0xd0], &mut []), Err(17));
    assert!((25_000..=25_010).contains(&wire.time.wrapping_sub(started)));
    wire.finished(1, 0);
}

#[test]
fn bme280_request_over_gpio_returns_compensated_measurements() {
    let coefficients: [i16; 12] = [
        27504, 26435, -1000, -29059, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000,
    ];
    let mut calibration: Vec<u8> = coefficients
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    calibration.extend([0, 75]);
    let mut wire = Wire::new();
    for (write, reply) in [
        (&[0xd0][..], &[0x60][..]),
        (&[0xf3], &[0]),
        (&[0xf4, 0], &[]),
        (&[0xf3], &[0]),
        (&[0x88], &calibration[..16]),
        (&[0x98], &calibration[16..]),
        (&[0xe1], &[0x6a, 0x01, 0, 0x14, 0x2e, 0x03, 30]),
        (&[0xf5, 0], &[]),
        (&[0xf2, 1], &[]),
        (&[0xf4, 0x25], &[]),
        (&[0xf3], &[0]),
        (&[0xf7], &[0x65, 0x5a, 0xc0, 0x7e, 0xed, 0x00, 0x75, 0x30]),
    ] {
        wire.sensor_transaction(write, reply);
    }
    let frame = Frame {
        version: 1,
        operation: protocol::BME280_SAMPLE,
        request: 1,
        payload: &[0x76],
    };
    let elapsed = Cell::new(0u32);
    let mut out = [0; 12];
    assert_eq!(
        service::command(
            &frame,
            &mut out,
            [0x19, 0x18],
            true,
            false,
            || {
                elapsed.set(elapsed.get() + 100);
                elapsed.get()
            },
            |address, write, read| exchange(&mut wire, address, write, read)
        ),
        Some(Ok(12))
    );
    let result: Vec<u32> = out
        .chunks_exact(4)
        .map(|field| u32::from_le_bytes(field.try_into().unwrap()))
        .collect();
    assert_eq!(result, [2508, 100_653, 47_515]);
    wire.finished(20, 12);
}
