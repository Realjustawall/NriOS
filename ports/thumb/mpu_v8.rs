use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

const SECURE: usize = 0xe000_ed90;
const NONSECURE: usize = 0xe002_ed90;
const TYPE: usize = 0x00;
const CTRL: usize = 0x04;
const RNR: usize = 0x08;
const RBAR: usize = 0x0c;
const RLAR: usize = 0x10;
const MAIR0: usize = 0x30;
const SAU_CTRL: usize = 0xe000_edd0;
const ENABLE_WITH_BACKGROUND: u32 = 0b111;
const ENABLE_DENY_ALL: u32 = 0b011;
const CODE_RX: u32 = 0b11 << 1;
const STACK_RW_XN: u32 = (0b01 << 1) | 1;
const NORMAL_NONCACHEABLE: u32 = 0x44;
const REQUIRED_REGIONS: u32 = 3;

unsafe fn read(base: usize, offset: usize) -> u32 {
    unsafe { read_volatile((base + offset) as *const u32) }
}

unsafe fn write(base: usize, offset: usize, value: u32) {
    unsafe { write_volatile((base + offset) as *mut u32, value) }
}

unsafe fn sync() {
    unsafe { asm!("dsb sy", "isb sy", options(nostack)) }
}

unsafe fn clear(base: usize, from: u32, count: u32) {
    for index in from..count {
        unsafe {
            write(base, RNR, index);
            write(base, RLAR, 0);
        }
    }
}

pub fn available() -> bool {
    unsafe {
        let secure_regions = (read(SECURE, TYPE) >> 8) & 0xff;
        let nonsecure_regions = (read(NONSECURE, TYPE) >> 8) & 0xff;
        if secure_regions < REQUIRED_REGIONS || nonsecure_regions == 0 {
            return false;
        }
        // This profile deliberately runs only in Secure state. Disable SAU
        // regions and deny all CPU access through the Non-secure MPU bank,
        // including addresses for which the implementation fixes attribution.
        write(SAU_CTRL, 0, 0);
        write(NONSECURE, CTRL, 0);
        clear(NONSECURE, 0, nonsecure_regions);
        write(NONSECURE, CTRL, ENABLE_DENY_ALL);

        write(SECURE, CTRL, 0);
        clear(SECURE, 0, secure_regions);
        write(SECURE, MAIR0, NORMAL_NONCACHEABLE);
        write(SECURE, CTRL, ENABLE_WITH_BACKGROUND);
        sync();
        let enabled = read(SAU_CTRL, 0) & 0b11 == 0
            && read(NONSECURE, CTRL) & 0b111 == ENABLE_DENY_ALL
            && read(SECURE, MAIR0) & 0xff == NORMAL_NONCACHEABLE
            && read(SECURE, CTRL) & 0b111 == ENABLE_WITH_BACKGROUND;
        disable();
        enabled
    }
}

pub struct Region {
    pub base: u32,
    pub size: u32,
}

impl Region {
    unsafe fn write(self, index: u32, permissions: u32) {
        debug_assert!(self.size >= 32 && self.size.is_multiple_of(32));
        debug_assert!(self.base.is_multiple_of(32));
        unsafe {
            write(SECURE, RNR, index);
            write(SECURE, RBAR, self.base | permissions);
            // Inclusive 32-byte-aligned limit, attribute slot 0, enabled.
            write(SECURE, RLAR, ((self.base + self.size - 1) & !31) | 1);
        }
    }
}

/// Map only the running task's arenas and the small SVC gateway.
pub unsafe fn enable(code: Region, stack: Region, unused_stack: u32, gateway: Region) {
    debug_assert_eq!(unused_stack, 0);
    unsafe {
        code.write(0, CODE_RX);
        stack.write(1, STACK_RW_XN);
        gateway.write(2, CODE_RX);
        write(SECURE, CTRL, ENABLE_WITH_BACKGROUND);
        sync();
    }
}

pub unsafe fn disable() {
    unsafe {
        write(SECURE, CTRL, 0);
        sync();
    }
}
