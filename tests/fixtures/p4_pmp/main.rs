#![no_std]
#![no_main]

// Reset-state CPU fixture, loaded into emulated RAM, not an ESP boot image.
use core::arch::{asm, global_asm};

#[path = "../../../firmware/src/p4_pmp.rs"]
mod pmp;
global_asm!(include_str!("../../../firmware/src/p4_clic.S"));
global_asm!(
    r#".section .entry,"ax""#,
    ".global start",
    "start:",
    "la sp, _stack",
    "csrci mstatus, 8",
    "j p4_fixture_main",
);

const MAILBOX: *mut u32 = 0x4ff53f00 as *mut u32;
const RUNNING: u32 = 0x4e52_5000;
const PASS: u32 = 0x4e52_5041;
const FAIL: u32 = 0x4e52_5046;
const U_MODE: u32 = 0x20_0080; // TW, MPIE, MPP=U.
const CAUSE_MASK: u32 = 0x8000_0fff;
const SYSTIMER_INT_RAW: u32 = 0x500e_2068; // ESP32-P4 SYSTIMER base + read-only probe offset.
const LAST_STAGE: u32 = 9;

#[repr(C)]
struct Context {
    gpr: [u32; 32],
    pc: u32,
    address: u32,
}

#[repr(align(256))]
struct Stack([u8; pmp::PAGE]);

unsafe extern "C" {
    fn nrios_p4_enter(context: &mut Context, mode: u32) -> u32;
    static nrios_p4_fixture: [u8; 68];
    static nrios_p4_stack_rw: u8;
    static nrios_p4_load: u8;
    static nrios_p4_store: u8;
    static nrios_p4_wait: u8;
    static mut nrios_p4_exec_buffer: [u8; pmp::PAGE];
}

fn publish(status: u32, stage: u32, cause: u32, address: u32) {
    // Publish details first so the QEMU monitor never sees an incomplete result.
    unsafe {
        MAILBOX.add(1).write_volatile(stage);
        MAILBOX.add(2).write_volatile(cause);
        MAILBOX.add(3).write_volatile(address);
        asm!("fence rw, rw", options(nostack));
        MAILBOX.write_volatile(status);
    }
}

fn done() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    publish(FAIL, u32::MAX, 0, 0);
    done()
}

#[unsafe(no_mangle)]
extern "C" fn p4_fixture_main() -> ! {
    publish(RUNNING, 0, 0, 0);
    let source = &raw const nrios_p4_fixture;
    let destination = &raw mut nrios_p4_exec_buffer;
    let code = destination.addr() as u32;
    unsafe {
        core::ptr::copy_nonoverlapping(source.cast::<u8>(), destination.cast::<u8>(), 68);
        asm!("fence rw, rw", "fence.i", options(nostack));
    }
    let relocated = |label: *const u8| code + (label.addr() - source.addr()) as u32;
    let stack_rw = relocated(&raw const nrios_p4_stack_rw);
    let load = relocated(&raw const nrios_p4_load);
    let store = relocated(&raw const nrios_p4_store);
    let wait = relocated(&raw const nrios_p4_wait);
    let mut stack = Stack([0xa5; pmp::PAGE]);
    let mut peer = Stack([0x5a; pmp::PAGE]);
    let stack_base = stack.0.as_mut_ptr() as u32;
    let peer_base = peer.0.as_mut_ptr() as u32;
    let baseline = pmp::read();
    let value = 0x1234_abcd;
    for (stage, (pc, address, cause, pc_after, check_address)) in [
        (stack_rw, 0, 8, stack_rw + 8, false),
        (load, peer_base, 5, load, true),
        (store, peer_base, 7, store, true),
        (store, code, 7, store, true),
        (stack_base, stack_base, 1, stack_base, true),
        // The mailbox is a separate kernel-owned SRAM buffer.
        (load, MAILBOX as u32, 5, load, true),
        (load, SYSTIMER_INT_RAW, 5, load, true),
        // This QEMU build reports the following PC for its WFI/TW trap.
        (wait, 0, 2, wait + 4, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut frame = Context {
            gpr: [0; 32],
            pc,
            address: 0,
        };
        frame.gpr[2] = stack_base + pmp::PAGE as u32;
        frame.gpr[10] = value;
        frame.gpr[11] = address;
        publish(RUNNING, stage as u32 + 1, 0, pc);
        let actual =
            unsafe { pmp::with_window(code, stack_base, || nrios_p4_enter(&mut frame, U_MODE)) }
                .unwrap_or(u32::MAX);
        if actual & CAUSE_MASK != cause
            || frame.pc != pc_after
            || (check_address && frame.address != address)
            || pmp::read() != baseline
            || frame.gpr[10] != value
        {
            publish(FAIL, stage as u32 + 1, actual, frame.pc);
            done();
        }
    }
    if stack.0[252..] != value.to_le_bytes() || peer.0 != [0x5a; pmp::PAGE] {
        publish(FAIL, LAST_STAGE, 0, 0);
    } else {
        publish(PASS, LAST_STAGE, 0, 0);
    }
    done();
}
