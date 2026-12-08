//! PMP lease for the internal ESP32-P4 privilege fixture.
use core::arch::asm;

pub const PAGE: usize = 256;
const PMP_MAP: u32 = 0x0018_1b1d; // RX, RW, catch-all deny; no lock bits.
const PMP_ALL: u32 = 0x3fff_ffff;

fn supported() -> bool {
    let misa: u32;
    unsafe { asm!("csrr {}, misa", out(reg) misa, options(nomem, nostack)) };
    misa & (1 << 20) != 0
}

pub fn read() -> (u32, [u32; 3]) {
    let (cfg, a, b, all);
    unsafe {
        asm!(
            "csrr {cfg}, pmpcfg0",
            "csrr {a}, pmpaddr0", "csrr {b}, pmpaddr1", "csrr {all}, pmpaddr2",
            cfg=out(reg) cfg, a=out(reg) a, b=out(reg) b, all=out(reg) all,
            options(nomem, nostack),
        );
    }
    (cfg, [a, b, all])
}

unsafe fn write(cfg: u32, addresses: [u32; 3]) {
    // Deactivate our entries before updating bounds; leave other CSRs alone.
    unsafe {
        asm!(
            "csrw pmpcfg0, zero",
            "csrw pmpaddr0, {a}", "csrw pmpaddr1, {b}", "csrw pmpaddr2, {all}",
            "csrw pmpcfg0, {cfg}",
            "fence rw, rw", "fence.i",
            cfg=in(reg) cfg, a=in(reg) addresses[0],
            b=in(reg) addresses[1], all=in(reg) addresses[2],
            options(nostack),
        );
    }
}

/// Call only on the tested P4 core with CLIC interrupts masked, and with one
/// unique kernel-owned code page and one unique stack page.
pub unsafe fn with_window<T>(code: u32, stack: u32, f: impl FnOnce() -> T) -> Option<T> {
    if !supported() || code == stack || code as usize % PAGE != 0 || stack as usize % PAGE != 0 {
        return None;
    }
    let previous = read();
    if previous.0 != 0 {
        return None;
    }
    let napot = |page: u32| (page >> 2) | (PAGE as u32 / 8 - 1);
    let bounds = [napot(code), napot(stack), PMP_ALL];
    unsafe { write(PMP_MAP, bounds) };
    let result = (read() == (PMP_MAP, bounds)).then(f);
    unsafe { write(previous.0, previous.1) };
    assert!(
        read() == previous,
        "P4 PMP fixture could not restore machine state"
    );
    result
}
