use core::arch::{asm, global_asm};
use core::ptr::{addr_of_mut, read_volatile, write_bytes, write_volatile};

use nrios_core::kernel::{self, CrashHistory, Mailbox, Message, RestartBudget, RunQueue};
use nrios_core::package::{MAX_CODE, MAX_STACK, Package};
use nrios_core::protocol::{self, CrashRecord, FaultLocation, Frame};
use nrios_core::stack_usage::{self, Observation};

const SLOTS: usize = 2;
const REGION: usize = 4096;
const MAX_EVENTS: usize = 8;
pub const QUANTUM_US: u32 = 1500;
const TOTAL_QUANTA: u16 = 64;
const TOTAL_TRAPS: u16 = 512;
const TOTAL_BUS_CALLS: u8 = 16;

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
    Paused,
}

impl State {
    fn holds_slot(self) -> bool {
        matches!(self, Self::Runnable | Self::Paused)
    }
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
    bus_transfers: u8,
    version: u32,
    code_crc: u32,
    code_len: u16,
    weight: u8,
    entry: u16,
    recovery: RestartBudget,
    mailbox: Mailbox,
    stack_usage: Observation,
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
            bus_transfers: 0,
            version: 0,
            code_crc: 0,
            code_len: 0,
            weight: kernel::MIN_WEIGHT,
            entry: 0,
            recovery: RestartBudget::disabled(),
            mailbox: Mailbox::new(),
            stack_usage: Observation { peak: None, outside: false },
        }
    }
    fn reset_execution(&mut self, slot: usize) {
        let code = unsafe { code_ptr(slot) }.addr();
        let stack = unsafe { stack_ptr(slot) };
        // This kernel owns the context and stack whenever an application is not dispatched.
        unsafe { write_bytes(stack, 0, MAX_STACK) };
        self.context = Context {
            regs: [0; 32],
            pc: (code + usize::from(self.entry)) as u32,
            fault_address: 0,
        };
        self.context.regs[1] = (code + MAX_CODE + 16) as u32;
        self.context.regs[2] = (stack.addr() + MAX_STACK) as u32;
        self.context.regs[10] = (code + MAX_CODE) as u32;
        self.info.state = State::Runnable;
        self.info.pc = self.context.pc;
        self.info.exit_code = 0;
        self.info.cause = 0;
        self.info.address = 0;
        self.info.quanta = 0;
        self.info.last_event = None;
        self.events = [0; MAX_EVENTS];
        self.count = 0;
        self.traps = 0;
        self.bus_transfers = 0;
        self.mailbox = Mailbox::new();
        self.stack_usage = Observation::default();
    }

    fn code_intact(&self, slot: usize) -> bool {
        let ptr = unsafe { code_ptr(slot) };
        // Use 32-bit volatile reads; some ESP instruction RAM does not support byte reads.
        let words = (0..usize::from(self.code_len) / 4)
            .map(|at| unsafe { read_volatile(ptr.add(at)) }.to_le_bytes());
        // Stream checksums without allocating a second copy of native code.
        nrios_core::crc32_bytes(words.flatten()) == self.code_crc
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

pub trait TaskIo {
    fn pin_call(&mut self, _operation: u32, _app_id: u32, _pin: u32, _argument: u32) -> u32 {
        3 // Unsupported on this runtime or denied by its execution policy.
    }

    fn bus_call(&mut self, _operation: u32, _app_id: u32, _arguments: [u32; 3]) -> (u32, u32) {
        (3, 0)
    }

    fn data_call(&mut self, _operation: u32, _app_id: u32, _key: u32, _value: u32) -> (u32, u32) {
        (3, 0)
    }

    fn record_event(&mut self, _app_id: u32, _version: u32, _value: u32) {}
    fn debug_initial_dispatch(&mut self, _info: [u32; 6]) {}


    fn release_all(&mut self, _app_id: u32) {}
}

struct NoTaskIo;
impl TaskIo for NoTaskIo {}

#[allow(dead_code)] // The ESP and RP2350 firmware use different policies.
pub enum Access {
    Trusted,
    OpportunisticPmp,
    RequiredPmp,
}

pub struct Scheduler<T> {
    tasks: [Task; SLOTS],
    queue: RunQueue,
    timer: T,
    pmp: bool,
    require_pmp: bool,
    last_fault: Option<Fault>,
    crashes: CrashHistory,
    pending_fault: Option<nrios_core::fault_log::Fault>,
    observe_stacks: bool,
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
            queue: RunQueue::default(),
            timer,
            pmp,
            require_pmp,
            last_fault: None,
            crashes: CrashHistory::default(),
            pending_fault: None,
            observe_stacks: false,
        }
    }

    #[allow(dead_code)] // Only opted-in board firmware consumes this RAM notification.
    pub fn take_pending_fault(&mut self) -> Option<nrios_core::fault_log::Fault> {
        self.pending_fault.take()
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

    #[allow(dead_code)] // Only opted-in board adapters expose telemetry.
    pub fn with_stack_observation(mut self, enabled: bool) -> Self {
        self.observe_stacks = enabled;
        self
    }

    #[allow(dead_code)] // Only opted-in board adapters expose telemetry.
    pub fn stack_report(&self, out: &mut [u8]) -> core::result::Result<usize, u8> {
        if !self.observe_stacks { return Err(13); }
        if out.len() < stack_usage::HEADER_LEN + SLOTS * stack_usage::ROW_LEN { return Err(3); }
        out[0] = stack_usage::SCHEMA;
        out[1] = 0;
        let mut end = stack_usage::HEADER_LEN;
        for task in self.tasks.iter().filter(|task| task.info.state.holds_slot()) {
            let row = stack_usage::Row {
                id: task.info.id,
                version: task.version,
                paused: task.info.state == State::Paused,
                slot_bytes: MAX_STACK as u16,
                observation: task.stack_usage,
            };
            out[end..end + stack_usage::ROW_LEN].copy_from_slice(&row.encode());
            end += stack_usage::ROW_LEN;
            out[1] += 1;
        }
        Ok(end)
    }

    pub fn active(&self, id: u32) -> bool {
        self.tasks
            .iter()
            .any(|task| task.info.state.holds_slot() && task.info.id == id)
    }

    pub fn fault_report(
        &self,
        frame: &Frame<'_>,
        out: &mut [u8],
    ) -> Option<core::result::Result<usize, u8>> {
        if frame.operation == protocol::TASK_RECOVERY_INFO {
            if !frame.payload.is_empty() {
                return Some(Err(3));
            }
            let mut end = 1;
            for task in self
                .tasks
                .iter()
                .filter(|task| task.info.state != State::Empty)
            {
                let (limit, used) = task.recovery.counts();
                out[end..end + 4].copy_from_slice(&task.info.id.to_le_bytes());
                out[end + 4] = limit;
                out[end + 5] = used;
                end += 6;
            }
            out[0] = ((end - 1) / 6) as u8;
            return Some(Ok(end));
        }
        if frame.operation == protocol::CRASH_HISTORY {
            if !frame.payload.is_empty() {
                return Some(Err(3));
            }
            let mut end = 1;
            for record in self.crashes.newest() {
                out[end..end + CrashRecord::LENGTH].copy_from_slice(&record.encode());
                end += CrashRecord::LENGTH;
            }
            out[0] = ((end - 1) / CrashRecord::LENGTH) as u8;
            return Some(Ok(end));
        }
        if !matches!(
            frame.operation,
            protocol::LAST_RUN_FAULT | protocol::LAST_FAULT_LOCATION
        ) {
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
            .find(|task| task.info.id == id && task.info.state.holds_slot())
        {
            task.info.state = State::Stopped;
            task.mailbox = Mailbox::new();
            true
        } else {
            false
        }
    }

    pub fn pause(&mut self, id: u32) -> bool {
        self.set_paused(id, State::Runnable, State::Paused)
    }

    pub fn resume(&mut self, id: u32) -> bool {
        self.set_paused(id, State::Paused, State::Runnable)
    }

    fn set_paused(&mut self, id: u32, previous: State, next: State) -> bool {
        if let Some(task) = self
            .tasks
            .iter_mut()
            .find(|task| task.info.id == id && task.info.state == previous)
        {
            task.info.state = next;
            true
        } else {
            false
        }
    }

    pub fn start(&mut self, package: Package<'_>) -> Option<usize> {
        self.start_weighted(package, kernel::MIN_WEIGHT)
    }

    pub fn start_weighted(&mut self, package: Package<'_>, weight: u8) -> Option<usize> {
        self.start_recoverable(package, weight, 0)
    }

    pub fn start_recoverable(
        &mut self,
        package: Package<'_>,
        weight: u8,
        restarts: u8,
    ) -> Option<usize> {
        let recovery = RestartBudget::new(restarts)?;
        if !kernel::valid_weight(weight)
            || (self.require_pmp && !self.pmp)
            || self.active(package.metadata.id)
        {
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
                    .position(|task| !task.info.state.holds_slot())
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
        }
        task.weight = weight;
        task.recovery = recovery;
        task.entry = package.metadata.entry;
        task.info.id = package.metadata.id;
        task.version = package.metadata.version;
        task.code_crc = nrios_core::crc32(package.code);
        task.code_len = package.metadata.code_len;
        task.reset_execution(index);
        self.tasks[index] = task;
        Some(index)
    }

    #[allow(dead_code)] // Board adapters can supply their own task I/O.
    pub fn step(&mut self) {
        self.step_with(&mut NoTaskIo);
    }

    pub fn step_with(&mut self, io: &mut impl TaskIo) {
        let weights = self.tasks.each_ref().map(|task| {
            if task.info.state == State::Runnable {
                task.weight
            } else {
                0
            }
        });
        if let Some(index) = self.queue.dispatch(weights) {
            self.advance(index, io);
        }
    }

    #[allow(dead_code)] // Board adapters can supply their own task I/O.
    pub fn run(&mut self, package: Package<'_>) -> core::result::Result<Result, u8> {
        self.run_with(package, &mut NoTaskIo)
    }

    pub fn run_with(
        &mut self,
        package: Package<'_>,
        io: &mut impl TaskIo,
    ) -> core::result::Result<Result, u8> {
        let index = self.start(package).ok_or(12u8)?;
        while self.tasks[index].info.state == State::Runnable {
            self.step_with(io);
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

    fn advance(&mut self, index: usize, io: &mut impl TaskIo) {
        let mut send = None;
        let mut pin_call = None;
        let mut bus_call = None;
        let mut data_call = None;
        let task = &mut self.tasks[index];
        if task.traps == 0 {
            io.debug_initial_dispatch([
                index as u32, task.info.id, task.version,
                unsafe { code_ptr(index) }.addr() as u32,
                u32::from(task.code_len), u32::from(task.entry),
            ]);
        }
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
        if self.observe_stacks && cause != u32::MAX {
            let top = (unsafe { stack_ptr(index) }.addr() + MAX_STACK) as u32;
            task.stack_usage.sample(top, MAX_STACK as u16, task.context.regs[2]);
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
                    io.record_event(task.info.id, task.version, event);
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
                4 => {
                    let target = task.context.regs[10];
                    let message = Message {
                        sender: task.info.id,
                        value: task.context.regs[11],
                    };
                    send = Some((target, message));
                }
                5 => {
                    if let Some(message) = task.mailbox.receive() {
                        task.context.regs[10] = 0;
                        task.context.regs[11] = message.sender;
                        task.context.regs[12] = message.value;
                    } else {
                        task.context.regs[10] = 1;
                        task.context.regs[11] = 0;
                        task.context.regs[12] = 0;
                    }
                }
                operation @ 6..=8 => {
                    pin_call = Some((operation, task.context.regs[10], task.context.regs[11]));
                }
                operation @ 9..=12 => {
                    if operation >= 11 && task.bus_transfers >= TOTAL_BUS_CALLS {
                        task.info.state = State::BudgetExceeded;
                    } else {
                        if operation >= 11 {
                            task.bus_transfers += 1;
                        }
                        bus_call = Some((
                            operation,
                            [
                                task.context.regs[10],
                                task.context.regs[11],
                                task.context.regs[12],
                            ],
                        ));
                    }
                }
                operation @ 13..=15 => {
                    data_call = Some((operation, task.context.regs[10], task.context.regs[11]));
                }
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
        if task.info.state != State::Runnable {
            send = None;
            task.mailbox = Mailbox::new();
            io.release_all(task.info.id);
        } else if let Some((operation, pin, argument)) = pin_call {
            task.context.regs[10] = io.pin_call(operation, task.info.id, pin, argument);
        } else if let Some((operation, arguments)) = bus_call {
            let (status, data) = io.bus_call(operation, task.info.id, arguments);
            task.context.regs[10] = status;
            task.context.regs[11] = data;
        } else if let Some((operation, key, value)) = data_call {
            let (status, data) = io.data_call(operation, task.info.id, key, value);
            task.context.regs[10] = status;
            task.context.regs[11] = data;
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
            let kind = if task.info.state == State::BudgetExceeded {
                2
            } else {
                protocol::FAULT_RISCV_TRAP
            };
            self.crashes.record(CrashRecord {
                sequence: 0,
                app_id: task.info.id,
                cause: task.info.cause,
                pc,
                quanta: task.info.quanta,
                kind,
            });
            self.pending_fault = Some(nrios_core::fault_log::Fault {
                app_id: task.info.id,
                version: task.version,
                code_crc: task.code_crc,
                cause: task.info.cause,
                offset: location.map(|location| location.offset),
                kind,
            });
            self.last_fault = Some(Fault {
                id: task.info.id,
                pc,
                kind,
                location,
            });
        }
        if task.info.state == State::Faulted && task.recovery.available() && task.code_intact(index)
        {
            task.recovery.consume();
            task.reset_execution(index);
            self.queue.yield_after::<SLOTS>(index);
        }
        if let Some((id, message)) = send {
            let result = if id == message.sender {
                1
            } else {
                match self
                    .tasks
                    .iter_mut()
                    .find(|peer| peer.info.id == id && peer.info.state.holds_slot())
                {
                    Some(peer) => {
                        if peer.mailbox.send(message) {
                            0
                        } else {
                            2
                        }
                    }
                    None => 1,
                }
            };
            self.tasks[index].context.regs[10] = result;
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
