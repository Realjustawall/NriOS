use core::arch::{asm, global_asm};
use core::ptr::addr_of_mut;

use nrios_core::package::{self, Metadata, Package};
use nrios_core::protocol::{self, BoundedDecoder, Frame, MAX_RESPONSE, encoded_capacity};

#[path = "../common/app_repository.rs"]
mod app_repository;
use super::{CAPACITY, CODE, CORE_HZ, SIGNED, STACK, TARGET, UART_CR1, parse_package};
#[cfg(feature = "qemu-volatile")]
use app_repository::VOLATILE_STORAGE;
use app_repository::{INSTALL_LIMIT, Repository, Scratch, invalid};

#[cfg(feature = "protected-mpu")]
#[cfg_attr(not(nrios_armv8m), path = "mpu.rs")]
#[cfg_attr(nrios_armv8m, path = "mpu_v8.rs")]
mod mpu;

#[cfg_attr(not(feature = "protected-mpu"), repr(align(16)))]
#[cfg_attr(all(feature = "protected-mpu", nrios_stm32), repr(align(1024)))]
#[cfg_attr(
    all(feature = "protected-mpu", not(any(nrios_stm32, nrios_armv8m))),
    repr(align(2048))
)]
#[cfg_attr(all(feature = "protected-mpu", nrios_armv8m), repr(align(32)))]
struct CodeArena([u8; CODE]);

#[cfg_attr(not(feature = "protected-mpu"), repr(align(16)))]
#[cfg_attr(all(feature = "protected-mpu", nrios_stm32), repr(align(1024)))]
#[cfg_attr(
    all(feature = "protected-mpu", not(any(nrios_stm32, nrios_armv8m))),
    repr(align(4096))
)]
#[cfg_attr(all(feature = "protected-mpu", nrios_armv8m), repr(align(32)))]
struct StackArena([u8; STACK_ARENA_SIZE]);

const SLOTS: usize = 2;
const APP_STACK_SIZE: usize = STACK + 48; // Room for exception entry and alignment.
#[cfg(all(feature = "protected-mpu", not(nrios_armv8m)))]
const STACK_ARENA_SIZE: usize = APP_STACK_SIZE.next_power_of_two();
#[cfg(all(feature = "protected-mpu", nrios_armv8m))]
const STACK_ARENA_SIZE: usize = APP_STACK_SIZE.next_multiple_of(32);
#[cfg(not(feature = "protected-mpu"))]
const STACK_ARENA_SIZE: usize = APP_STACK_SIZE;
#[cfg(all(feature = "protected-mpu", not(nrios_armv8m)))]
const DISABLED_STACK_SUBREGIONS: usize =
    (STACK_ARENA_SIZE - APP_STACK_SIZE) / (STACK_ARENA_SIZE / 8);
#[cfg(any(not(feature = "protected-mpu"), nrios_armv8m))]
const DISABLED_STACK_SUBREGIONS: usize = 0;

// SysTick is 24-bit. The 168 MHz clock needs a sub-millisecond clamp.
const RUN_CYCLES: u32 = if CORE_HZ / 10 > 0x0100_0000 {
    0x0100_0000
} else {
    CORE_HZ / 10
};
const SLICE_CYCLES: u32 = CORE_HZ / 1000;
const SLICE_LIMIT: u16 = 1000;
const MIN_SLICE_CYCLES: u32 = 32;
const _: () = assert!(RUN_CYCLES <= 0x0100_0000 && SLICE_CYCLES > 1);

#[repr(C)]
struct Arenas {
    code: [CodeArena; SLOTS],
    stack: [StackArena; SLOTS],
}

static mut ARENAS: Arenas = Arenas {
    code: [const { CodeArena([0; CODE]) }; SLOTS],
    stack: [const { StackArena([0; STACK_ARENA_SIZE]) }; SLOTS],
};
static mut EVENT_ARENAS: [Events; SLOTS] = [Events::EMPTY; SLOTS];

global_asm!(
    include_str!("context.S"),
    fault_status = const matches!(
        TARGET,
        package::Target::Stm32f100rb | package::Target::Stm32f205Qemu | package::Target::Stm32f405 | package::Target::Rp2350Arm
    ) as u8,
    uart_cr1 = const UART_CR1,
    protected = const cfg!(feature = "protected-mpu") as u8,
    protected_v8 = const cfg!(all(feature = "protected-mpu", nrios_armv8m)) as u8,
);

#[derive(Clone, Copy)]
#[repr(C)]
struct Events {
    values: [u32; 8],
    count: usize,
}

impl Events {
    const EMPTY: Self = Self {
        values: [0; 8],
        count: 0,
    };
}

unsafe extern "C" fn emit(context: *mut Events, value: u32) -> i32 {
    // Preemption can interrupt this callback. Publish count only after the
    // value is written, and do not hold a reference across dispatch boundaries.
    unsafe {
        let count = core::ptr::addr_of_mut!((*context).count);
        let index = count.read_volatile();
        if index >= 8 {
            return -1;
        }
        core::ptr::addr_of_mut!((*context).values)
            .cast::<u32>()
            .add(index)
            .write_volatile(value);
        count.write_volatile(index + 1);
    }
    0
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Context {
    psp: u32,
    saved: [u32; 8],
    stack_start: u32,
    last_frame: u32,
    remaining: u32,
    #[cfg(feature = "protected-mpu")]
    code: u32,
    #[cfg(feature = "protected-mpu")]
    stack: u32,
    #[cfg(feature = "protected-mpu")]
    events: *mut Events,
}

const _: () = {
    assert!(core::mem::offset_of!(Context, saved) == 4);
    assert!(core::mem::offset_of!(Context, stack_start) == 36);
    assert!(core::mem::offset_of!(Context, last_frame) == 40);
    assert!(core::mem::offset_of!(Context, remaining) == 44);
};

unsafe extern "C" {
    fn nrios_thumb_enter(context: *mut Context, reload: u32, interrupt_on_uart: u32) -> u64;
    fn nrios_thumb_exit();
    #[cfg(feature = "protected-mpu")]
    fn nrios_thumb_emit();
    #[cfg(feature = "protected-mpu")]
    static nrios_thumb_gateway: u8;
    #[cfg(feature = "protected-mpu")]
    static nrios_thumb_after_emit: u8;
    #[cfg(feature = "protected-mpu")]
    static nrios_thumb_after_exit: u8;
}

#[cfg(feature = "protected-mpu")]
#[unsafe(no_mangle)]
unsafe extern "C" fn nrios_thumb_syscall(frame: *mut u32, context: *const Context) -> u32 {
    // The parked kernel frame supplies context. The app supplies only a value
    // and its hardware frame, which is range checked before any dereference.
    let context = unsafe { &*context };
    if frame.addr() < context.stack_start as usize
        || frame.addr() > context.last_frame as usize
        || !frame.addr().is_multiple_of(4)
    {
        return 1;
    }
    unsafe {
        let pc = frame.add(6).read();
        if pc == (&raw const nrios_thumb_after_exit).addr() as u32 {
            return 0;
        }
        if pc == (&raw const nrios_thumb_after_emit).addr() as u32 {
            let value = frame.add(1).read();
            frame.write(emit(context.events, value) as u32);
            return 4;
        }
    }
    1
}

fn prepare(index: usize, package: Package<'_>) -> (Context, u32) {
    // All native dispatch and preparation is owned by the UART loop on core 0.
    unsafe {
        let code_arena = addr_of_mut!(ARENAS.code).cast::<CodeArena>().add(index);
        let stack_arena = addr_of_mut!(ARENAS.stack).cast::<StackArena>().add(index);
        let code = addr_of_mut!((*code_arena).0).cast::<u8>();
        let stack = addr_of_mut!((*stack_arena).0).cast::<u8>();
        let events = addr_of_mut!(EVENT_ARENAS).cast::<Events>().add(index);
        core::ptr::write_bytes(
            code_arena.cast::<u8>(),
            0,
            core::mem::size_of::<CodeArena>(),
        );
        core::ptr::write_bytes(stack, 0, STACK_ARENA_SIZE);
        core::ptr::copy_nonoverlapping(package.code.as_ptr(), code, package.code.len());
        events.write(Events::EMPTY);
        let entry = (code.addr() + usize::from(package.metadata.entry)) as u32;
        let frame = stack.add(STACK_ARENA_SIZE - 32).cast::<u32>();
        #[cfg(not(feature = "protected-mpu"))]
        let (callback, opaque) = (emit as *const () as u32, events.addr() as u32);
        #[cfg(feature = "protected-mpu")]
        let (callback, opaque) = (nrios_thumb_emit as *const () as u32 | 1, 0);
        // Basic hardware exception frame without floating-point context.
        frame.cast::<[u32; 8]>().write([
            callback,
            opaque,
            0,
            0,
            0,
            nrios_thumb_exit as *const () as u32 | 1,
            entry,
            1 << 24,
        ]);
        asm!("dsb sy", "isb sy", options(nostack));
        (
            Context {
                psp: frame.addr() as u32,
                saved: [0; 8],
                stack_start: (stack.addr() + DISABLED_STACK_SUBREGIONS * (STACK_ARENA_SIZE / 8))
                    as u32,
                last_frame: frame.addr() as u32,
                remaining: SLICE_CYCLES - 1,
                #[cfg(feature = "protected-mpu")]
                code: code.addr() as u32,
                #[cfg(feature = "protected-mpu")]
                stack: stack.addr() as u32,
                #[cfg(feature = "protected-mpu")]
                events,
            },
            entry,
        )
    }
}

fn dispatch(context: &mut Context, cycles: u32, receive_irq: bool) -> (u32, u8) {
    let raw = unsafe {
        #[cfg(feature = "protected-mpu")]
        mpu::enable(
            mpu::Region {
                base: context.code,
                size: core::mem::size_of::<CodeArena>() as u32,
            },
            mpu::Region {
                base: context.stack,
                size: STACK_ARENA_SIZE as u32,
            },
            (1 << DISABLED_STACK_SUBREGIONS) - 1,
            mpu::Region {
                base: (&raw const nrios_thumb_gateway).addr() as u32,
                size: 32,
            },
        );
        let value = nrios_thumb_enter(context, cycles - 1, u32::from(receive_irq));
        #[cfg(feature = "protected-mpu")]
        mpu::disable();
        value
    };
    (raw as u32, (raw >> 32) as u8)
}

fn events(index: usize) -> Events {
    // Called after returning to MSP, while the app cannot change the event buffer.
    unsafe {
        addr_of_mut!(EVENT_ARENAS)
            .cast::<Events>()
            .add(index)
            .read()
    }
}

#[derive(Clone, Copy)]
struct RunFault {
    app_id: u32,
    kind: u8,
    pc: u32,
    location: Option<protocol::FaultLocation>,
}

#[derive(Default)]
struct AppImage {
    version: u32,
    code_crc: u32,
    code_len: u16,
}

impl AppImage {
    fn from_package(package: &Package<'_>) -> Self {
        Self {
            version: package.metadata.version,
            code_crc: nrios_core::crc32(package.code),
            code_len: package.metadata.code_len,
        }
    }

    fn fault_location(&self, index: usize, id: u32, pc: u32) -> Option<protocol::FaultLocation> {
        let base =
            unsafe { addr_of_mut!(ARENAS.code).cast::<CodeArena>().add(index) }.addr() as u32;
        let offset = pc.checked_sub(base)?;
        (offset < u32::from(self.code_len)).then_some(protocol::FaultLocation {
            app_id: id,
            version: self.version,
            code_crc: self.code_crc,
            offset: offset as u16,
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
enum State {
    #[default]
    Empty = 0,
    Runnable = 1,
    Exited = 2,
    Faulted = 3,
    Stopped = 4,
    BudgetExceeded = 5,
}

#[derive(Default)]
struct Task {
    context: Context,
    image: AppImage,
    id: u32,
    state: State,
    exit: u32,
    cause: u32,
    pc: u32,
    quanta: u16,
    last_event: Option<u32>,
}

struct Scheduler {
    tasks: [Task; SLOTS],
    next: usize,
    last_fault: Option<RunFault>,
    isolated: bool,
}

impl Scheduler {
    fn new() -> Self {
        Self {
            tasks: Default::default(),
            next: 0,
            last_fault: None,
            #[cfg(feature = "protected-mpu")]
            isolated: mpu::available(),
            #[cfg(not(feature = "protected-mpu"))]
            isolated: false,
        }
    }

    fn check_dispatch(&self) -> Result<(), u8> {
        if cfg!(feature = "protected-mpu") && !self.isolated {
            Err(18)
        } else {
            Ok(())
        }
    }

    fn active(&self, id: u32) -> bool {
        self.tasks
            .iter()
            .any(|task| task.id == id && task.state == State::Runnable)
    }

    fn start(&mut self, package: Package<'_>) -> Result<(), u8> {
        self.check_dispatch()?;
        let id = package.metadata.id;
        if self.active(id) {
            return Err(12);
        }
        let index = self
            .tasks
            .iter()
            .position(|task| task.id == id)
            .or_else(|| {
                self.tasks
                    .iter()
                    .position(|task| task.state == State::Empty)
            })
            .or_else(|| {
                self.tasks
                    .iter()
                    .position(|task| task.state != State::Runnable)
            })
            .ok_or(12u8)?;
        let image = AppImage::from_package(&package);
        let (context, pc) = prepare(index, package);
        self.tasks[index] = Task {
            context,
            image,
            id,
            pc,
            state: State::Runnable,
            ..Task::default()
        };
        Ok(())
    }

    fn stop(&mut self, id: u32) -> Result<(), u8> {
        let task = self
            .tasks
            .iter_mut()
            .find(|task| task.id == id && task.state == State::Runnable)
            .ok_or(8u8)?;
        task.state = State::Stopped;
        Ok(())
    }

    fn step(&mut self) {
        for offset in 0..SLOTS {
            let index = (self.next + offset) % SLOTS;
            let task = &mut self.tasks[index];
            if task.state != State::Runnable {
                continue;
            }
            self.next = (index + 1) % SLOTS;
            let cycles = (task.context.remaining + 1).clamp(MIN_SLICE_CYCLES, SLICE_CYCLES);
            let (value, reason) = dispatch(&mut task.context, cycles, true);
            let captured = events(index);
            if captured.count != 0 {
                task.last_event = Some(captured.values[captured.count - 1]);
            }
            if reason == 0 {
                task.exit = value;
                task.state = State::Exited;
                task.pc = 0;
            } else {
                task.pc = value;
                if reason == 2 {
                    task.quanta += 1;
                    task.context.remaining = SLICE_CYCLES - 1;
                }
                if reason == 1 || task.quanta == SLICE_LIMIT {
                    task.state = if reason == 1 {
                        State::Faulted
                    } else {
                        State::BudgetExceeded
                    };
                    task.cause = u32::from(reason);
                    self.last_fault = Some(RunFault {
                        app_id: task.id,
                        kind: reason,
                        pc: value,
                        location: task.image.fault_location(index, task.id, value),
                    });
                }
            }
            break;
        }
    }

    fn run(&mut self, package: Package<'_>, out: &mut [u8]) -> Result<usize, u8> {
        self.check_dispatch()?;
        if self.active(package.metadata.id) {
            return Err(12);
        }
        let index = self
            .tasks
            .iter()
            .position(|task| task.state != State::Runnable)
            .ok_or(12u8)?;
        let id = package.metadata.id;
        let image = AppImage::from_package(&package);
        let (mut context, _) = prepare(index, package);
        let (value, reason) = dispatch(&mut context, RUN_CYCLES, false);
        if reason != 0 {
            self.last_fault = Some(RunFault {
                app_id: id,
                kind: reason,
                pc: value,
                location: image.fault_location(index, id, value),
            });
            return Err(11);
        }
        let events = events(index);
        out[..4].copy_from_slice(&value.to_le_bytes());
        out[4] = events.count as u8;
        for (index, event) in events.values[..events.count].iter().enumerate() {
            out[5 + index * 4..9 + index * 4].copy_from_slice(&event.to_le_bytes());
        }
        Ok(5 + events.count * 4)
    }

    fn snapshot(&self, out: &mut [u8]) -> usize {
        let mut count = 0;
        out[1] = u8::from(self.isolated);
        for task in self.tasks.iter().filter(|task| task.state != State::Empty) {
            let at = 2 + count * 28;
            let item = &mut out[at..at + 28];
            item[..4].copy_from_slice(&task.id.to_le_bytes());
            item[4] = task.state as u8;
            item[5..9].copy_from_slice(&task.exit.to_le_bytes());
            item[9..13].copy_from_slice(&task.cause.to_le_bytes());
            item[13..17].copy_from_slice(&task.pc.to_le_bytes());
            item[17..21].fill(0);
            item[21..23].copy_from_slice(&task.quanta.to_le_bytes());
            item[23] = u8::from(task.last_event.is_some());
            item[24..28].copy_from_slice(&task.last_event.unwrap_or_default().to_le_bytes());
            count += 1;
        }
        out[0] = count as u8;
        2 + count * 28
    }
}

fn metadata(app: Metadata, out: &mut [u8]) {
    out[..4].copy_from_slice(&app.id.to_le_bytes());
    out[4..8].copy_from_slice(&app.version.to_le_bytes());
    out[8..10].copy_from_slice(&app.code_len.to_le_bytes());
    out[10..12].copy_from_slice(&app.entry.to_le_bytes());
    out[12..14].copy_from_slice(&app.stack.to_le_bytes());
    out[14..30].copy_from_slice(&app.name);
}

fn command(
    frame: &Frame<'_>,
    store: &mut Repository,
    work: &mut Scratch,
    scheduler: &mut Scheduler,
    out: &mut [u8],
) -> Result<usize, u8> {
    if frame.version != protocol::VERSION {
        return Err(1);
    }
    match (frame.operation, frame.payload) {
        (protocol::INFO, []) => {
            out[..2].copy_from_slice(&TARGET.architecture().to_le_bytes());
            out[2..4].copy_from_slice(&package::ABI.to_le_bytes());
            out[4] = 2;
            out[5..7].copy_from_slice(&(CODE as u16).to_le_bytes());
            out[7..9].copy_from_slice(&(STACK as u16).to_le_bytes());
            out[9..13].copy_from_slice(&super::FLASH_BYTES.to_le_bytes());
            out[13..17].copy_from_slice(&super::RAM_BYTES.to_le_bytes());
            out[17..21].copy_from_slice(&CAPACITY.to_le_bytes());
            Ok(21)
        }
        (protocol::LIST, []) => {
            let mut count = 0;
            for app in store.list(work)?.into_iter().flatten() {
                let at = 1 + count * 30;
                metadata(app, &mut out[at..at + 30]);
                count += 1;
            }
            out[0] = count as u8;
            Ok(1 + count * 30)
        }
        (protocol::INSTALL, bytes) => {
            let incoming = parse_package(bytes).map_err(invalid)?.metadata;
            if scheduler.active(incoming.id) {
                return Err(12);
            }
            metadata(store.install(bytes, incoming, work)?, out);
            Ok(30)
        }
        (protocol::SECURITY_INFO, []) => {
            out[..2].copy_from_slice(&[u8::from(SIGNED), u8::from(scheduler.isolated)]);
            Ok(2)
        }
        (protocol::TASK_LIST, []) => Ok(scheduler.snapshot(out)),
        (protocol::RUN | protocol::REMOVE | protocol::TASK_START | protocol::TASK_STOP, bytes)
            if bytes.len() == 4 =>
        {
            let id = u32::from_le_bytes(bytes.try_into().map_err(|_| 3u8)?);
            match frame.operation {
                protocol::RUN => scheduler.run(store.load(id, work)?, out),
                protocol::TASK_START => {
                    scheduler.start(store.load(id, work)?)?;
                    Ok(scheduler.snapshot(out))
                }
                protocol::TASK_STOP => {
                    scheduler.stop(id)?;
                    Ok(scheduler.snapshot(out))
                }
                _ => {
                    if scheduler.active(id) {
                        return Err(12);
                    }
                    store.remove(id, work)?;
                    Ok(0)
                }
            }
        }
        (protocol::LAST_RUN_FAULT, []) => match scheduler.last_fault {
            None => Ok(0),
            Some(fault) => {
                out[..4].copy_from_slice(&fault.app_id.to_le_bytes());
                out[4] = fault.kind;
                out[5..9].copy_from_slice(&fault.pc.to_le_bytes());
                Ok(9)
            }
        },
        (protocol::LAST_FAULT_LOCATION, []) => {
            let Some(location) = scheduler.last_fault.and_then(|fault| fault.location) else {
                return Ok(0);
            };
            out[..protocol::FaultLocation::LENGTH].copy_from_slice(&location.encode());
            Ok(protocol::FaultLocation::LENGTH)
        }
        (
            protocol::INFO
            | protocol::LIST
            | protocol::REMOVE
            | protocol::RUN
            | protocol::LAST_RUN_FAULT
            | protocol::LAST_FAULT_LOCATION
            | protocol::TASK_LIST
            | protocol::TASK_START
            | protocol::TASK_STOP
            | protocol::SECURITY_INFO,
            _,
        ) => Err(3),
        _ => Err(2),
    }
}

pub trait Serial {
    /// Return Ok(None) when idle, and Err(()) when the receiver drops bytes.
    fn receive(&mut self) -> Result<Option<u8>, ()>;
    fn send(&mut self, bytes: &[u8]);
}

pub fn serve(
    mut uart: impl Serial,
    mut extension: impl FnMut(&Frame<'_>, &mut [u8]) -> Option<Result<usize, u8>>,
) -> ! {
    #[cfg(not(feature = "qemu-volatile"))]
    let mut repository = Repository::new();
    #[cfg(not(feature = "qemu-volatile"))]
    let store = &mut repository;
    #[cfg(feature = "qemu-volatile")]
    let store = unsafe { &mut *addr_of_mut!(VOLATILE_STORAGE) };
    let mut scheduler = Scheduler::new();
    let mut work = Scratch::new();
    let mut decoder = BoundedDecoder::<{ INSTALL_LIMIT + 10 }>::new();
    let mut response = [0; MAX_RESPONSE];
    let mut wire = [0; encoded_capacity(MAX_RESPONSE)];
    loop {
        let byte = match uart.receive() {
            Ok(Some(byte)) => byte,
            Ok(None) => {
                scheduler.step();
                continue;
            }
            Err(()) => {
                decoder.reset();
                continue;
            }
        };
        if let Some(frame) = decoder.push(byte)
            && frame.operation & protocol::RESPONSE == 0
        {
            let result = if frame.version != protocol::VERSION {
                Err(1)
            } else if SIGNED
                && matches!(
                    frame.operation,
                    protocol::REMOVE
                        | protocol::GPIO_CONFIGURE
                        | protocol::GPIO_WRITE
                        | protocol::PWM_WRITE
                        | protocol::I2C_TRANSFER
                )
            {
                Err(13)
            } else {
                extension(&frame, &mut response[1..]).unwrap_or_else(|| {
                    command(&frame, store, &mut work, &mut scheduler, &mut response[1..])
                })
            };
            let length = match result {
                Ok(length) => {
                    response[0] = 0;
                    1 + length
                }
                Err(error) => {
                    response[0] = error;
                    1
                }
            };
            uart.send(protocol::encode_response(
                frame.operation,
                frame.request,
                &response[..length],
                &mut wire,
            ));
            scheduler.step();
        }
    }
}
