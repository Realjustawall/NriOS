#[path = "i2c_service.rs"]
mod service;

use super::hal::pac::{I2C0, RESETS};
use nrios_core::protocol::Frame;

const RATE_HZ: u32 = 100_000;
const TIMEOUT_US: u32 = 25_000;
const READ: u32 = 1 << 8;
const STOP: u32 = 1 << 9;
const RESTART: u32 = 1 << 10;
const ABORT_REASONS: u32 = 0x1ffff;
const NO_ACK: u32 = (1 << 0) | (1 << 3);

pub struct Bus {
    device: I2C0,
    clock_hz: u32,
    initialized: bool,
}

impl Bus {
    pub fn new(device: I2C0, clock_hz: u32) -> Self {
        Self {
            device,
            clock_hz,
            initialized: false,
        }
    }

    pub fn command(
        &mut self,
        frame: &Frame<'_>,
        out: &mut [u8],
        resets: &mut RESETS,
        now: impl Fn() -> u32,
    ) -> Option<Result<usize, u8>> {
        service::command(
            frame,
            out,
            [4, 5],
            self.initialized,
            crate::SIGNED,
            &now,
            |address, write, read| self.exchange(resets, address, write, read, &now),
        )
    }

    fn exchange(
        &mut self,
        resets: &mut RESETS,
        address: u8,
        write: &[u8],
        read: &mut [u8],
        now: &impl Fn() -> u32,
    ) -> Result<(), u8> {
        let started = now();
        let expired = || now().wrapping_sub(started) >= TIMEOUT_US;
        let result = self.transfer(resets, address, write, read, &expired);
        if result.is_err() {
            // Recover only I2C0. External devices continue to own their lines.
            resets.reset().modify(|_, w| w.i2c0().set_bit());
            self.initialized = false;
        }
        result
    }

    fn initialize(&mut self, resets: &mut RESETS, expired: &impl Fn() -> bool) -> Result<(), u8> {
        resets.reset().modify(|_, w| w.i2c0().set_bit());
        resets.reset().modify(|_, w| w.i2c0().clear_bit());
        while resets.reset_done().read().i2c0().bit_is_clear() {
            if expired() {
                return Err(17);
            }
        }

        let controller = &self.device;
        let half_period = (self.clock_hz / (2 * RATE_HZ)) as u16;
        let hold = ((self.clock_hz * 3 / 10_000_000) + 1) as u16;
        controller.ic_intr_mask().write(|w| unsafe { w.bits(0) });
        controller.ic_con().write(|w| {
            w.master_mode()
                .enabled()
                .ic_slave_disable()
                .slave_disabled()
                .speed()
                .standard()
                .ic_restart_en()
                .enabled()
                .rx_fifo_full_hld_ctrl()
                .enabled()
        });
        controller
            .ic_ss_scl_hcnt()
            .write(|w| unsafe { w.ic_ss_scl_hcnt().bits(half_period) });
        controller
            .ic_ss_scl_lcnt()
            .write(|w| unsafe { w.ic_ss_scl_lcnt().bits(half_period) });
        controller
            .ic_sda_hold()
            .write(|w| unsafe { w.ic_sda_tx_hold().bits(hold) });
        self.initialized = true;
        Ok(())
    }

    fn transfer(
        &mut self,
        resets: &mut RESETS,
        address: u8,
        write: &[u8],
        read: &mut [u8],
        expired: &impl Fn() -> bool,
    ) -> Result<(), u8> {
        if !self.initialized {
            self.initialize(resets, expired)?;
        }
        let controller = &self.device;
        controller.ic_enable().write(|w| w.enable().disabled());
        self.wait(expired, || {
            controller.ic_enable_status().read().ic_en().bit_is_clear()
        })?;
        controller.ic_clr_intr().read();
        controller
            .ic_tar()
            .write(|w| unsafe { w.ic_tar().bits(u16::from(address)) });
        controller.ic_enable().write(|w| w.enable().enabled());
        self.wait(expired, || {
            controller.ic_enable_status().read().ic_en().bit_is_set()
        })?;

        for (index, &byte) in write.iter().enumerate() {
            self.wait(expired, || {
                controller.ic_status().read().tfnf().bit_is_set()
            })?;
            let stop = read.is_empty() && index + 1 == write.len();
            let command = u32::from(byte) | if stop { STOP } else { 0 };
            controller
                .ic_data_cmd()
                .write(|w| unsafe { w.bits(command) });
        }

        let read_len = read.len();
        for (index, byte) in read.iter_mut().enumerate() {
            self.wait(expired, || {
                controller.ic_status().read().tfnf().bit_is_set()
            })?;
            let restart = index == 0 && !write.is_empty();
            let stop = index + 1 == read_len;
            let command = READ | if restart { RESTART } else { 0 } | if stop { STOP } else { 0 };
            controller
                .ic_data_cmd()
                .write(|w| unsafe { w.bits(command) });
            // Read only one byte at a time to keep RX headroom on either chip.
            self.wait(expired, || {
                controller.ic_status().read().rfne().bit_is_set()
            })?;
            *byte = controller.ic_data_cmd().read().dat().bits();
        }
        self.wait(expired, || {
            controller.ic_raw_intr_stat().read().stop_det().bit_is_set()
        })?;
        controller.ic_clr_stop_det().read();
        Ok(())
    }

    fn wait(&self, expired: &impl Fn() -> bool, ready: impl Fn() -> bool) -> Result<(), u8> {
        loop {
            let is_ready = ready();
            let abort = self.device.ic_tx_abrt_source().read().bits() & ABORT_REASONS;
            if abort != 0 {
                self.device.ic_clr_tx_abrt().read();
                return Err(if abort & !NO_ACK == 0 { 16 } else { 15 });
            }
            if is_ready {
                return Ok(());
            }
            if expired() {
                return Err(17);
            }
        }
    }
}
