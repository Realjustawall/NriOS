//! Standard-mode software I²C over open-drain GPIO and a microsecond timer.

const HALF_PERIOD_US: u32 = 6;
const TIMEOUT_US: u32 = 25_000;
const BUS_ERROR: u8 = 15;
const NO_ACK: u8 = 16;
const TIMEOUT: u8 = 17;

pub trait Lines {
    fn set_scl(&mut self, release: bool);
    fn set_sda(&mut self, release: bool);
    fn scl(&mut self) -> bool;
    fn sda(&mut self) -> bool;
    fn now_us(&mut self) -> u32;
}

pub fn exchange(
    lines: &mut impl Lines,
    address: u8,
    write: &[u8],
    read: &mut [u8],
) -> Result<(), u8> {
    let started = lines.now_us();
    let mut master = Master { lines, started };
    let result = master.transfer(address, write, read);
    let result = match result {
        Ok(()) | Err(NO_ACK) => master.stop().and(result),
        // An external master or a stalled clock may own the bus. Release our
        // pins without trying to clock that transaction or force a STOP.
        Err(_) => result,
    };
    master.lines.set_sda(true);
    master.lines.set_scl(true);
    result
}

enum Bit {
    Write(bool),
    Read,
}

struct Master<'a, L> {
    lines: &'a mut L,
    started: u32,
}

impl<L: Lines> Master<'_, L> {
    fn transfer(&mut self, address: u8, write: &[u8], read: &mut [u8]) -> Result<(), u8> {
        self.start()?;
        if !write.is_empty() {
            self.write_byte(address << 1)?;
            for &byte in write {
                self.write_byte(byte)?;
            }
        }
        if !read.is_empty() {
            if !write.is_empty() {
                self.start()?;
            }
            self.write_byte((address << 1) | 1)?;
            let last = read.len() - 1;
            for (index, byte) in read.iter_mut().enumerate() {
                *byte = self.read_byte()?;
                self.bit(Bit::Write(index == last))?;
            }
        }
        Ok(())
    }

    fn start(&mut self) -> Result<(), u8> {
        self.lines.set_sda(true);
        self.delay()?;
        self.raise_clock()?;
        self.delay()?;
        if !self.lines.sda() {
            return Err(BUS_ERROR);
        }
        self.lines.set_sda(false);
        self.delay()?;
        self.lines.set_scl(false);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), u8> {
        self.lines.set_sda(false);
        self.delay()?;
        self.raise_clock()?;
        self.delay()?;
        self.lines.set_sda(true);
        self.delay()?;
        self.lines.sda().then_some(()).ok_or(BUS_ERROR)
    }

    fn write_byte(&mut self, byte: u8) -> Result<(), u8> {
        for index in (0..8).rev() {
            self.bit(Bit::Write(byte & (1 << index) != 0))?;
        }
        if self.bit(Bit::Read)? {
            Err(NO_ACK)
        } else {
            Ok(())
        }
    }

    fn read_byte(&mut self) -> Result<u8, u8> {
        let mut byte = 0;
        for _ in 0..8 {
            byte = (byte << 1) | u8::from(self.bit(Bit::Read)?);
        }
        Ok(byte)
    }

    fn bit(&mut self, bit: Bit) -> Result<bool, u8> {
        self.lines.set_sda(!matches!(bit, Bit::Write(false)));
        self.delay()?;
        self.raise_clock()?;
        self.delay()?;
        let observed = self.lines.sda();
        if matches!(bit, Bit::Write(true)) && !observed {
            return Err(BUS_ERROR);
        }
        self.lines.set_scl(false);
        Ok(observed)
    }

    fn raise_clock(&mut self) -> Result<(), u8> {
        self.lines.set_scl(true);
        loop {
            let now = self.lines.now_us();
            self.check_deadline(now)?;
            if self.lines.scl() {
                return Ok(());
            }
        }
    }

    fn delay(&mut self) -> Result<(), u8> {
        let start = self.lines.now_us();
        loop {
            let now = self.lines.now_us();
            self.check_deadline(now)?;
            if now.wrapping_sub(start) >= HALF_PERIOD_US {
                return Ok(());
            }
        }
    }

    fn check_deadline(&self, now: u32) -> Result<(), u8> {
        if now.wrapping_sub(self.started) >= TIMEOUT_US {
            Err(TIMEOUT)
        } else {
            Ok(())
        }
    }
}
