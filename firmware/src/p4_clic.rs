//! Internal single-core CLIC transition self-test. No public app ABI.
use core::arch::{asm, global_asm};
use esp_hal::interrupt::{InterruptHandler, Priority};
use esp_hal::peripherals::SYSTIMER;
use esp_hal::time::Duration;
use esp_hal::timer::{OneShotTimer, systimer::SystemTimer};

#[cfg(feature = "p4-clic-selftest")]
#[path = "p4_pmp.rs"]
mod pmp;
global_asm!(include_str!("p4_clic.S"));

const CODE_PAGE: usize = 256;
#[cfg(feature = "p4-lifecycle-selftest")]
use nrios_core::package::Package;

#[repr(C)]
struct Context {
    gpr: [u32; 32],
    pc: u32,
    address: u32,
}

#[repr(align(256))]
struct Stack([u8; 256]);

unsafe extern "C" {
    fn nrios_p4_enter(context: &mut Context, mode: u32) -> u32;
    #[cfg(feature = "p4-clic-selftest")]
    static nrios_p4_fixture: [u8; 68];
    #[cfg(feature = "p4-clic-selftest")]
    static nrios_p4_spin: u8;
    #[cfg(feature = "p4-clic-selftest")]
    static nrios_p4_fixture_end: u8;
    static mut nrios_p4_exec_buffer: [u8; CODE_PAGE];
}

const _: () = {
    assert!(core::mem::offset_of!(Context, pc) == 128);
    assert!(core::mem::offset_of!(Context, address) == 132);
};

impl Context {
    #[cfg(feature = "p4-clic-selftest")]
    fn new(pc: u32, stack: &mut Stack, initial: u32) -> Self {
        let mut gpr = [0; 32];
        for (reg, value) in gpr.iter_mut().enumerate().skip(1) {
            *value = 0x1234_5678 ^ reg as u32 ^ initial;
        }
        gpr[2] = stack.0.as_mut_ptr() as u32 + stack.0.len() as u32;
        gpr[10] = initial;
        Self {
            gpr,
            pc,
            address: 0,
        }
    }
}

fn kernel_csrs() -> [u32; 9] {
    let (a, b, c, d, e, f, g, h, i);
    unsafe {
        asm!(
            "csrr {a}, mtvec", "csrr {b}, 0x307", "csrr {c}, mstatus", "csrr {d}, mscratch",
            "csrr {e}, mcause", "csrr {f}, mepc", "csrr {g}, mtval", "csrr {h}, 0x347",
            "csrr {i}, 0xfb1", // mintstatus: includes the active interrupt level
            a=out(reg)a, b=out(reg)b, c=out(reg)c, d=out(reg)d,
            e=out(reg)e, f=out(reg)f, g=out(reg)g, h=out(reg)h, i=out(reg)i,
            options(nomem, nostack)
        );
    }
    [a, b, c, d, e, f, g, h, i]
}

fn run_slice(
    timer: &mut OneShotTimer<'static, esp_hal::Blocking>,
    context: &mut Context,
    arm: bool,
) -> (u32, bool, bool) {
    critical_section::with(|_| {
        if arm {
            timer
                .schedule(Duration::from_micros(1_000))
                .expect("fixed probe timeout");
            timer.listen();
        }
        let before = kernel_csrs();
        // Callers supply only the linked transition fixtures or an exact
        // allowlisted trial image. Entry is at thread level on core 0.
        let cause = unsafe { nrios_p4_enter(context, 0x1880) };
        let restored = kernel_csrs() == before;
        let elapsed = SYSTIMER::regs().int_raw().read().target(0).bit_is_set();
        timer.unlisten();
        timer.stop();
        timer.clear_interrupt();
        (cause, restored, elapsed)
    })
}

#[cfg(feature = "p4-clic-selftest")]
fn stage_fixtures() -> Option<(u32, u32)> {
    let source = (&raw const nrios_p4_fixture).cast::<u8>();
    let spin = (&raw const nrios_p4_spin)
        .addr()
        .checked_sub(source.addr())?;
    let size = (&raw const nrios_p4_fixture_end)
        .addr()
        .checked_sub(source.addr())?;
    if spin >= size || size != 68 || size % 4 != 0 || spin % 4 != 0 {
        return None;
    }
    let destination = (&raw mut nrios_p4_exec_buffer).cast::<u8>();
    // Both labels and the unique reserved execution buffer are defined in the
    // same test assembly. This is the only writer and the other hart is parked.
    unsafe {
        core::ptr::copy_nonoverlapping(source, destination, size);
        asm!("fence rw, rw", "fence.i", options(nostack));
    }
    Some((destination as u32, destination as u32 + spin as u32))
}

#[cfg(feature = "p4-clic-selftest")]
pub fn selftest(systimer: SYSTIMER<'static>) -> bool {
    let original = kernel_csrs();
    if original[0] & 0x3f != 3 || original[7] != 0 || original[8] >> 24 != 0 {
        return false;
    }
    let mut timer = fixture_timer(systimer);
    let Some((fixture, spin)) = stage_fixtures() else {
        return false;
    };
    let mut stack_a = Stack([0xa5; 256]);
    let mut stack_b = Stack([0x5a; 256]);
    let mut a = Context::new(fixture, &mut stack_a, 40);
    let mut b = Context::new(spin, &mut stack_b, 0);
    let mut expected_a = a.gpr;
    let mut expected_b = b.gpr;
    let (cause, restored, _) = run_slice(&mut timer, &mut a, false);
    if cause & 0x8000_0fff != 11 || !restored || a.pc != fixture + 4 || a.gpr[10] != 41 {
        return false;
    }
    let (cause, restored, elapsed) = run_slice(&mut timer, &mut b, true);
    // HAL maps priority 1 to CLIC interrupt 16 on ESP32-P4.
    if cause & 0x8000_0fff != 0x8000_0010
        || !restored
        || !elapsed
        || !(spin..spin + 8).contains(&b.pc)
        || b.gpr[10] == 0
    {
        return false;
    }
    a.pc += 4;
    let (cause, restored, _) = run_slice(&mut timer, &mut a, false);
    if cause & 0x8000_0fff != 11 || !restored || a.pc != fixture + 12 || a.gpr[10] != 43 {
        return false;
    }
    a.pc += 4;
    let (cause, restored, _) = run_slice(&mut timer, &mut a, false);
    if cause & 0x8000_0fff != 2 || !restored || a.pc != fixture + 16 {
        return false;
    }
    a.pc += 4;
    let (cause, restored, _) = run_slice(&mut timer, &mut a, false);
    expected_a[10] = 43;
    expected_b[10] = b.gpr[10];
    cause & 0x8000_0fff == 2
        && restored
        && a.pc == fixture + 20
        && a.gpr == expected_a
        && b.gpr == expected_b
        && stack_a.0 == [0xa5; 256]
        && stack_b.0 == [0x5a; 256]
        && kernel_csrs() == original
        && refuses_inherited_permissions(fixture, &mut stack_a)
}

// The standard ROM + ESP-IDF boot path has already installed locked,
// higher-priority regions. Verify the gate declines entry without modifying
// them. This is separate from the reset-state PMP positive test.
#[cfg(feature = "p4-clic-selftest")]
fn refuses_inherited_permissions(code: u32, stack: &mut Stack) -> bool {
    critical_section::with(|_| {
        let before = pmp::read();
        let base = stack.0.as_mut_ptr() as u32;
        before.0 != 0
            && unsafe { pmp::with_window(code, base, || ()) }.is_none()
            && pmp::read() == before
    })
}

fn fixture_timer(systimer: SYSTIMER<'static>) -> OneShotTimer<'static, esp_hal::Blocking> {
    let mut timer = OneShotTimer::new(SystemTimer::new(systimer).alarm0);
    timer.set_interrupt_handler(InterruptHandler::new(unexpected, Priority::Priority1));
    timer.unlisten();
    timer
}

#[cfg(feature = "p4-lifecycle-selftest")]
pub struct Trial(OneShotTimer<'static, esp_hal::Blocking>);

#[cfg(feature = "p4-lifecycle-selftest")]
impl Trial {
    pub fn new(systimer: SYSTIMER<'static>) -> Self {
        Self(fixture_timer(systimer))
    }

    pub fn run(&mut self, package: Package<'_>) -> Result<i32, u8> {
        // There is no general M-mode loader. Match the complete executable
        // and every semantic header field against these internal fixtures.
        let m = package.metadata;
        let (name, value): (&[u8], u32) = match (m.id, m.version) {
            (10, 1) => (b"First", 42),
            (10, 2) => (b"First", 43),
            (20, 1) => (b"Peer", 67),
            _ => return Err(18),
        };
        let expected = [0x513 | (value << 20), 0x200893, 0x73, 0];
        let exact_code = package.code.len() == 16
            && package
                .code
                .chunks_exact(4)
                .zip(expected)
                .all(|(bytes, word): (&[u8], u32)| bytes == word.to_le_bytes());
        if !exact_code
            || m.code_len != 16
            || m.entry != 0
            || m.stack != 64
            || !m.name.starts_with(name)
            || m.name[name.len()..].iter().any(|&byte| byte != 0)
        {
            return Err(18);
        }

        let original = kernel_csrs();
        if original[0] & 0x3f != 3 || original[7] != 0 || original[8] >> 24 != 0 {
            return Err(11);
        }

        let destination = (&raw mut nrios_p4_exec_buffer).cast::<u8>();
        // After the full-byte comparison this copies known immutable bytes
        // from the validated RAM snapshot. No flash or UART is read mid-copy.
        unsafe {
            core::ptr::write_bytes(destination, 0, CODE_PAGE);
            core::ptr::copy_nonoverlapping(package.code.as_ptr(), destination, package.code.len());
            asm!("fence rw, rw", "fence.i", options(nostack));
        }
        let mut stack = Stack([0; 256]);
        let mut context = Context {
            gpr: [0; 32],
            pc: destination as u32,
            address: 0,
        };
        context.gpr[2] = stack.0.as_mut_ptr() as u32 + stack.0.len() as u32;
        // A genuine timer can occasionally win the first instruction window.
        // Retry only from the saved PC and only for this known timer's vector.
        let result = (0..3)
            .find_map(|_| {
                let (cause, restored, elapsed) = run_slice(&mut self.0, &mut context, true);
                match (cause & 0x8000_0fff, restored, elapsed) {
                    (11, true, _)
                        if context.pc == destination as u32 + 8
                            && context.gpr[17] == 2
                            && context.gpr[10] == value =>
                    {
                        Some(Ok(context.gpr[10] as i32))
                    }
                    (0x8000_0010, true, true)
                        if (destination as u32..destination as u32 + 12).contains(&context.pc) =>
                    {
                        None
                    }
                    _ => Some(Err(11)),
                }
            })
            .unwrap_or(Err(11));
        unsafe {
            core::ptr::write_bytes(destination, 0, CODE_PAGE);
            asm!("fence rw, rw", "fence.i", options(nostack));
        }
        result
    }
}

extern "C" fn unexpected() {
    // The timer is armed and disarmed with kernel interrupts masked.
}
