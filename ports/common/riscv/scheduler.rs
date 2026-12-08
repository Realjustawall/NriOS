use core::arch::{asm, global_asm};
use core::ptr::{addr_of_mut, write_bytes, write_volatile};

use nrios_core::package::{MAX_CODE, MAX_STACK, Package};
use nrios_core::protocol::{self, FaultLocation, Frame};

const SLOTS: usize = 2;
const REGION: usize = 4096;
const MAX_EVENTS: usize = 8;
pub const QUANTUM_US: u32 = 1500;
const TOTAL_QUANTA: u16 = 64;
const TOTAL_TRAPS: u16 = 512;

global_asm!(include_str!("switch.S"));

#[repr(C, align(2048))]
struct Stack([u8; MAX_STACK]);

static mut STACKS: [Stack; SLOTS] = [const { Stack([0; MAX_STACK]) }; SLOTS];

#[repr(C)]
struct Context {
    regs: [u32; 32],
    pc: u32,
    fault_address: u32,
}

unsafe extern "C" {
    static mut nrios_code: [u32; REGION * SLOTS / 4];
    fn nrios_enter(context: *mut Context, mode: u32) -> u32;
    fn nrios_pmp_config_clear() -> bool;
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    Runnable,
    Exited,
    Faulted,
    Stopped,
    BudgetExceeded,
}

#[derive(Clone, Copy)]
pub struct TaskInfo {
    pub id: u32,
    pub state: State,
    pub exit_code: i32,
    pub cause: u32,
    pub pc: u32,
    pub address: u32,
    pub quanta: u16,
    pub last_event: Option<u32>,
}

pub struct Result {
    pub exit_code: i32,
    pub events: [u32; MAX_EVENTS],
    pub count: usize,
}

struct Task {
    context: Context,
    info: TaskInfo,
    events: [u32; MAX_EVENTS],
    count: usize,
    traps: u16,
    version: u32,
    code_crc: u32,
    code_len: u16,
}

impl Task {
    const fn new() -> Self {
        Self {
            context: Context {
                regs: [0; 32],
                pc: 0,
                fault_address: 0,
            },
            info: TaskInfo {
                id: 0,
                state: State::Empty,
                exit_code: 0,
                cause: 0,
                pc: 0,
                address: 0,
                quanta: 0,
                last_event: None,
            },
            events: [0; MAX_EVENTS],
            count: 0,
            traps: 0,
            version: 0,
            code_crc: 0,
            code_len: 0,
        }
    }
}

struct Fault {
    id: u32,
    pc: u32,
    kind: u8,
    location: Option<FaultLocation>,
}

pub trait SliceTimer {
    fn dispatch<T>(&mut self, enter: impl FnOnce() -> T) -> T;
}

#[allow(dead_code)] // The ESP and RP2350 firmware use different policies.
pub enum Access {
    Trusted,
    OpportunisticPmp,
    RequiredPmp,
}

pub struct Scheduler<T> {
    tasks: [Task; SLOTS],
    next: usize,
    timer: T,
    pmp: bool,
    require_pmp: bool,
    last_fault: Option<Fault>,
}

impl<T: SliceTimer> Scheduler<T> {
    pub fn new(timer: T, access: Access) -> Self {
        let require_pmp = matches!(access, Access::RequiredPmp);
        let pmp = match access {
            Access::Trusted => false,
            Access::OpportunisticPmp => pmp_available(),
            Access::RequiredPmp => unsafe {
                // Require Hazard3's configurable entries to be unused. The catch-all
                // takes precedence over its hardwired ROM and peripheral entries.
                nrios_pmp_config_clear() && set_pmp(0, true) && {
                    clear_pmp();
                    set_pmp(1, true)
                }
            },
        };
        if pmp && require_pmp {
            unsafe { clear_pmp() };
        }
        Self {
            tasks: [const { Task::new() }; SLOTS],
            next: 0,
            timer,
            pmp,
            require_pmp,
            last_fault: None,
        }
    }

    pub fn isolated(&self) -> bool {
        self.pmp
    }

    pub fn list(&self) -> impl Iterator<Item = TaskInfo> + '_ {
        self.tasks
            .iter()
            .map(|task| task.info)
            .filter(|task| task.state != State::Empty)
    }

    pub fn active(&self, id: u32) -> bool {
        self.tasks
            .iter()
            .any(|task| task.info.state == State::Runnable && task.info.id == id)
    }

    pub fn fault_report(&self, frame: &Frame<'_>, out: &mut [u8]) -> Option<core::result::Result<usize, u8>> {
        if !matches!(frame.operation, protocol::LAST_RUN_FAULT | protocol::LAST_FAULT_LOCATION) {
            return None;
        }
        if !frame.payload.is_empty() {
            return Some(Err(3));
        }
        let Some(fault) = &self.last_fault else {
            return Some(Ok(0));
        };
        if frame.operation == protocol::LAST_RUN_FAULT {
            out[..4].copy_from_slice(&fault.id.to_le_bytes());
            out[4] = fault.kind;
            out[5..9].copy_from_slice(&fault.pc.to_le_bytes());
            return Some(Ok(9));
        }
        Some(Ok(fault.location.map_or(0, |location| {
            out[..FaultLocation::LENGTH].copy_from_slice(&location.encode());
            FaultLocation::LENGTH
        })))
    }

    pub fn stop(&mut self, id: u32) -> bool {
        if let Some(task) = self
            .tasks
            .iter_mut()
            .find(|task| task.info.id == id && task.info.state == State::Runnable)
        {
            task.info.state = State::Stopped;
            true
        } else {
            false
        }
    }

    pub fn start(&mut self, package: Package<'_>) -> Option<usize> {
        if (self.require_pmp && !self.pmp) || self.active(package.metadata.id) {
            return None;
        }
        let index = self
            .tasks
            .iter()
            .position(|task| task.info.id == package.metadata.id)
            .or_else(|| {
                self.tasks
                    .iter()
                    .position(|task| task.info.state == State::Empty)
            })
            .or_else(|| {
                self.tasks
                    .iter()
                    .position(|task| task.info.state != State::Runnable)
            })?;
        let mut task = Task::new();
        // One owner dispatches native execution on the single hart. Task code,
        // trampolines, and stacks are laid out in separate aligned regions.
        unsafe {
            let code = code_ptr(index);
            let (words, remainder) = package.code.as_chunks::<4>();
            debug_assert!(remainder.is_empty());
            for (offset, &word) in words.iter().enumerate() {
                write_volatile(code.add(offset), u32::from_le_bytes(word));
            }
            for offset in words.len()..MAX_CODE / 4 {
                write_volatile(code.add(offset), 0);
            }
            asm!("fence rw, rw", ".word 0x0000100f", options(nostack));
            let stack = stack_ptr(index);
            write_bytes(stack, 0, MAX_STACK);
            task.context.regs[1] = (code.addr() + MAX_CODE + 16) as u32;
            task.context.regs[2] = stack.add(MAX_STACK).addr() as u32;
            task.context.regs[10] = (code.addr() + MAX_CODE) as u32;
            task.context.pc = (code.addr() + usize::from(package.metadata.entry)) as u32;
        }
        task.info.id = package.metadata.id;
        task.version = package.metadata.version;
        task.code_crc = nrios_core::crc32(package.code);
        task.code_len = package.metadata.code_len;
        task.info.state = State::Runnable;
        task.info.pc = task.context.pc;
        self.tasks[index] = task;
        Some(index)
    }

    pub fn step(&mut self) {
        for offset in 0..SLOTS {
            let index = (self.next + offset) % SLOTS;
            if self.tasks[index].info.state == State::Runnable {
                self.next = (index + 1) % SLOTS;
                self.advance(index);
                break;
            }
        }
    }

    pub fn run(&mut self, package: Package<'_>) -> core::result::Result<Result, u8> {
        let index = self.start(package).ok_or(12u8)?;
        while self.tasks[index].info.state == State::Runnable {
            self.step();
        }
        let task = &self.tasks[index];
        if task.info.state != State::Exited {
            return Err(11);
        }
        Ok(Result {
            exit_code: task.info.exit_code,
            events: task.events,
            count: task.count,
        })
    }

    fn advance(&mut self, index: usize) {
        let task = &mut self.tasks[index];
        let timer = &mut self.timer;
        let isolated = self.pmp;
        let require_pmp = self.require_pmp;
        let cause = timer.dispatch(|| {
            // The context remains owned by the kernel until the task traps.
            unsafe {
                if (require_pmp && !isolated) || (isolated && !set_pmp(index, require_pmp)) {
                    return u32::MAX;
                }
                // TW prevents user-mode WFI and Hazard3's block/unblock hints.
                let mode = if require_pmp {
                    0x200080
                } else if isolated {
                    0x80
                } else {
                    0x1880
                };
                let cause = nrios_enter(&mut task.context, mode);
                if isolated {
                    clear_pmp();
                }
                cause
            }
        });
        if cause == u32::MAX && require_pmp {
            self.pmp = false;
        }
        task.info.pc = task.context.pc;
        task.info.address = task.context.fault_address;
        task.traps += 1;
        if cause != u32::MAX && cause & 0x8000_0000 != 0 {
            task.info.quanta += 1;
        } else if cause == if isolated { 8 } else { 11 } {
            task.context.pc = task.context.pc.wrapping_add(4);
            match task.context.regs[17] {
                1 => {
                    let event = task.context.regs[11];
                    task.info.last_event = Some(event);
                    if task.count < MAX_EVENTS {
                        task.events[task.count] = event;
                        task.count += 1;
                        task.context.regs[10] = 0;
                    } else {
                        task.context.regs[10] = u32::MAX;
                    }
                }
                2 => {
                    task.info.exit_code = task.context.regs[10] as i32;
                    task.info.state = State::Exited;
                }
                3 => {}
                _ => {
                    task.info.cause = cause;
                    task.info.state = State::Faulted;
                }
            }
        } else {
            task.info.cause = cause;
            task.info.state = State::Faulted;
        }
        if task.info.state == State::Runnable
            && (task.info.quanta >= TOTAL_QUANTA || task.traps >= TOTAL_TRAPS)
        {
            task.info.state = State::BudgetExceeded;
        }
        if matches!(task.info.state, State::Faulted | State::BudgetExceeded) {
            if cause == u32::MAX {
                // Policy rejected dispatch before the app executed.
                self.last_fault = None;
                return;
            }
            let pc = task.info.pc;
            let base = unsafe { code_ptr(index) }.addr() as u32;
            let location = pc.checked_sub(base)
                .filter(|offset| *offset < u32::from(task.code_len))
                .map(|offset| FaultLocation {
                    app_id: task.info.id,
                    version: task.version,
                    code_crc: task.code_crc,
                    offset: offset as u16,
                });
            self.last_fault = Some(Fault {
                id: task.info.id,
                pc,
                kind: if task.info.state == State::BudgetExceeded { 2 } else { protocol::FAULT_RISCV_TRAP },
                location,
            });
        }
    }
}

unsafe fn code_ptr(slot: usize) -> *mut u32 {
    unsafe {
        addr_of_mut!(nrios_code)
            .cast::<u32>()
            .add(slot * REGION / 4)
    }
}

unsafe fn stack_ptr(slot: usize) -> *mut u8 {
    unsafe { addr_of_mut!(STACKS).cast::<u8>().add(slot * MAX_STACK) }
}

fn pmp_available() -> bool {
    let misa: u32;
    let (c0, c1, c2, c3): (u32, u32, u32, u32);
    unsafe {
        asm!(
            "csrr {misa}, misa",
            "csrr {c0}, pmpcfg0", "csrr {c1}, pmpcfg1", "csrr {c2}, pmpcfg2", "csrr {c3}, pmpcfg3",
            misa = out(reg) misa, c0 = out(reg) c0, c1 = out(reg) c1,
            c2 = out(reg) c2, c3 = out(reg) c3, options(nostack),
        );
    }
    misa & (1 << 20) != 0 && [c0, c1, c2, c3] == [0; 4]
}

unsafe fn clear_pmp() {
    unsafe { asm!("csrw pmpcfg0, zero", options(nostack)) };
}

unsafe fn set_pmp(slot: usize, deny_default: bool) -> bool {
    const CODE_STACK: u32 = 0x1b1d; // NAPOT stack RW, code RX
    let code = (unsafe { code_ptr(slot) }.addr() >> 2) | ((REGION >> 3) - 1);
    let stack = (unsafe { stack_ptr(slot) }.addr() >> 2) | ((MAX_STACK >> 3) - 1);
    let expected = if deny_default {
        CODE_STACK | 0x18_0000
    } else {
        CODE_STACK
    };
    let mut readback: u32;
    unsafe {
        if deny_default {
            asm!("csrw pmpaddr2, {limit}", limit = in(reg) 0x3fff_ffffu32, options(nostack));
        }
        asm!(
            "csrw pmpaddr0, {code}", "csrw pmpaddr1, {stack}", "csrw pmpcfg0, {write}",
            "csrr {readback}, pmpcfg0",
            code = in(reg) code, stack = in(reg) stack, write = in(reg) expected,
            readback = out(reg) readback, options(nostack),
        );
        if deny_default && readback == expected {
            let (active_code, active_stack, limit): (usize, usize, usize);
            asm!("csrr {code}, pmpaddr0", "csrr {stack}, pmpaddr1", "csrr {limit}, pmpaddr2",
                code = out(reg) active_code, stack = out(reg) active_stack,
                limit = out(reg) limit, options(nostack));
            if (active_code, active_stack, limit) != (code, stack, 0x3fff_ffff) {
                clear_pmp();
                return false;
            }
        }
        if readback != expected {
            clear_pmp();
            return false;
        }
    }
    true
}
