use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

const TYPE: *const u32 = 0xe000_ed90usize as _;
const CTRL: *mut u32 = 0xe000_ed94usize as _;
const RNR: *mut u32 = 0xe000_ed98usize as _;
const RBAR: *mut u32 = 0xe000_ed9cusize as _;
const RASR: *mut u32 = 0xe000_eda0usize as _;

const READ_EXECUTE: u32 = 0b110 << 24;
const READ_WRITE: u32 = (1 << 28) | (0b011 << 24);
const NORMAL: u32 = (1 << 17) | (1 << 16);
const MIN_REGIONS: u32 = 3;
const DEVICE_REGIONS: u32 = 8;

pub fn available() -> bool {
    unsafe {
        if (read_volatile(TYPE) >> 8) & 0xff != DEVICE_REGIONS {
            return false;
        }
        // Confirm that the control register accepts the protection mode.
        write_volatile(CTRL, 0b111);
        asm!("dsb sy", "isb sy", options(nostack));
        let enabled = read_volatile(CTRL) & 0b111 == 0b111;
        disable();
        enabled
    }
}

pub struct Region {
    pub base: u32,
    pub size: u32,
}

impl Region {
    unsafe fn write(self, index: u32, permissions: u32, disabled: u32) {
        debug_assert!(self.size >= 32 && self.size.is_power_of_two());
        debug_assert!(self.base.is_multiple_of(self.size));
        unsafe {
            write_volatile(RNR, index);
            write_volatile(RBAR, self.base);
            write_volatile(
                RASR,
                permissions | NORMAL | (disabled << 8) | ((self.size.ilog2() - 1) << 1) | 1,
            );
        }
    }
}

/// The scheduler owns the MPU, with interrupts running privileged. Pass only
/// linker-isolated, mutually disjoint regions belonging to the current app.
pub unsafe fn enable(code: Region, stack: Region, unused_stack: u32, gateway: Region) {
    unsafe {
        // Keep any stale region from granting access. Kernel and handler
        // accesses continue to use the privileged background memory map.
        write_volatile(CTRL, 0);
        for index in MIN_REGIONS..DEVICE_REGIONS {
            write_volatile(RNR, index);
            write_volatile(RASR, 0);
        }
        code.write(0, READ_EXECUTE, 0);
        stack.write(1, READ_WRITE, unused_stack);
        gateway.write(2, READ_EXECUTE, 0);
        write_volatile(CTRL, 0b111);
        asm!("dsb sy", "isb sy", options(nostack));
    }
}

pub unsafe fn disable() {
    unsafe {
        write_volatile(CTRL, 0);
        asm!("dsb sy", "isb sy", options(nostack));
    }
}
