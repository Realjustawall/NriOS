use core::cell::Cell;

use super::{reg_read, reg_write};

const SYSTICK: usize = 0xe000_e010;
const RELOAD: u32 = 0x00ff_ffff;
#[cfg(not(feature = "qemu-volatile"))]
const CYCLES_PER_US: u32 = super::CORE_HZ / 1_000_000;
// The STM32VLDISCOVERY CPU clock in QEMU is fixed at 24 MHz.
#[cfg(feature = "qemu-modules")]
const CYCLES_PER_US: u32 = 24;

pub struct Clock(Cell<bool>);

impl Clock {
    pub const fn new() -> Self {
        Self(Cell::new(false))
    }

    pub fn now_us(&self) -> u32 {
        if !self.0.replace(true) {
            // The runtime has already stopped the app's SysTick. This clock owns it
            // only while handling this management request, with IRQ disabled.
            reg_write(SYSTICK + 4, RELOAD);
            reg_write(SYSTICK + 8, 0);
            reg_write(SYSTICK, 5);
            while reg_read(SYSTICK + 8) == 0 {
                core::hint::spin_loop();
            }
        }
        // Even at 24 MHz the ~699 ms counter period covers the complete
        // display update deadline and the final bounded bus transaction.
        (RELOAD - reg_read(SYSTICK + 8)) / CYCLES_PER_US
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        if self.0.get() {
            reg_write(SYSTICK, 0);
        }
    }
}
