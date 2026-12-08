#![no_std]
#![no_main]

#[cfg(any(
    all(feature = "hazard3-board", feature = "rv-virt"),
    not(any(feature = "hazard3-board", feature = "rv-virt"))
))]
compile_error!("Select exactly one RISC-V profile: hazard3 or rv-virt.");

#[cfg(feature = "protected-mpu")]
compile_error!("Select protected-pmp for the RISC-V port.");

#[cfg(all(feature = "signed-apps", not(feature = "protected-pmp")))]
compile_error!("RP2350 RISC-V signed applications require the protected PMP profile.");

#[cfg(all(
    feature = "signed-apps",
    feature = "hazard3-board",
    not(feature = "pico2-flash")
))]
compile_error!("Physical RP2350 signed applications require persistent flash storage.");

#[cfg(all(feature = "pico2-flash", feature = "qemu-volatile"))]
compile_error!("Select either the volatile or the persistent RISC-V profile.");

#[path = "../../../common/app_repository.rs"]
mod app_repository;
#[cfg(feature = "hazard3-board")]
mod board;
#[cfg(feature = "hazard3-board")]
#[path = "../board_io.rs"]
mod board_io;
#[cfg(feature = "hazard3-board")]
#[path = "../ecm.rs"]
mod ecm;
#[cfg(feature = "pico2-flash")]
#[path = "../flash.rs"]
mod flash;
#[path = "../../../common/policy.rs"]
mod policy;
#[path = "../../../common/riscv/scheduler.rs"]
mod scheduler;
#[cfg(feature = "rv-virt")]
mod virt;

#[cfg(feature = "qemu-volatile")]
use app_repository::VOLATILE_STORAGE;
use app_repository::{INSTALL_LIMIT, Repository, Scratch, invalid};
use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut, copy_nonoverlapping, read_volatile, write_volatile};
use nrios_core::package::{self, Metadata, Target};
use nrios_core::protocol::{self, BoundedDecoder, Frame, MAX_RESPONSE, encoded_capacity};
use policy::{SIGNED, parse as parse_package};
use scheduler::{Access, QUANTUM_US, Scheduler, SliceTimer};

const TARGET: Target = Target::Rp2350Riscv;
const SLOTS: usize = 2;
const CODE: usize = TARGET.limits().0;
const PROTECTED: bool = cfg!(feature = "protected-pmp");
#[cfg(feature = "pico2-flash")]
const CAPACITY: u32 = nrios_core::store::REGION_LEN;
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;

#[cfg(feature = "pico2-flash")]
fn open_store() -> nrios_core::store::Store<flash::Flash> {
    flash::open_store(parse_package, SIGNED)
}

pub trait Serial {
    fn receive(&mut self) -> Result<Option<u8>, ()>;
    fn send(&mut self, response: &[u8]);
}

pub struct MachineTimer {
    time: usize,
    compare: usize,
    ticks_per_us: u32,
}

impl MachineTimer {
    pub const fn new(time: usize, compare: usize, ticks_per_us: u32) -> Self {
        Self {
            time,
            compare,
            ticks_per_us,
        }
    }

    fn now(&self) -> u64 {
        unsafe {
            let time = self.time as *const u32;
            loop {
                let high = read_volatile(time.add(1));
                let low = read_volatile(time);
                if high == read_volatile(time.add(1)) {
                    return u64::from(high) << 32 | u64::from(low);
                }
            }
        }
    }
}

impl SliceTimer for MachineTimer {
    fn dispatch<T>(&mut self, enter: impl FnOnce() -> T) -> T {
        let until = self
            .now()
            .wrapping_add(u64::from(self.ticks_per_us * QUANTUM_US));
        unsafe {
            let compare = self.compare as *mut u32;
            write_volatile(compare, u32::MAX);
            write_volatile(compare.add(1), (until >> 32) as u32);
            write_volatile(compare, until as u32);
            asm!("fence iorw, iorw", "csrs mie, {mask}",
                 mask = in(reg) 1 << 7, options(nostack));
        }
        let result = enter();
        unsafe { asm!("csrc mie, {mask}", mask = in(reg) 1 << 7, options(nostack)) };
        result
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

fn tasks(scheduler: &Scheduler<MachineTimer>, out: &mut [u8]) -> usize {
    out[0] = 0;
    out[1] = u8::from(scheduler.isolated());
    let mut end = 2;
    for task in scheduler.list() {
        let bytes = &mut out[end..end + 28];
        bytes[..4].copy_from_slice(&task.id.to_le_bytes());
        bytes[4] = task.state as u8;
        bytes[5..9].copy_from_slice(&task.exit_code.to_le_bytes());
        bytes[9..13].copy_from_slice(&task.cause.to_le_bytes());
        bytes[13..17].copy_from_slice(&task.pc.to_le_bytes());
        bytes[17..21].copy_from_slice(&task.address.to_le_bytes());
        bytes[21..23].copy_from_slice(&task.quanta.to_le_bytes());
        bytes[23] = u8::from(task.last_event.is_some());
        bytes[24..28].copy_from_slice(&task.last_event.unwrap_or(0).to_le_bytes());
        out[0] += 1;
        end += 28;
    }
    end
}

fn command(
    frame: Frame<'_>,
    out: &mut [u8],
    store: &mut Repository,
    work: &mut Scratch,
    scheduler: &mut Scheduler<MachineTimer>,
    board: bool,
) -> Result<usize, u8> {
    if let Some(report) = scheduler.fault_report(&frame, out) {
        return report;
    }
    match (frame.operation, frame.payload) {
        (protocol::INFO, []) => {
            out[..2].copy_from_slice(&TARGET.architecture().to_le_bytes());
            out[2..4].copy_from_slice(&package::ABI.to_le_bytes());
            out[4] = SLOTS as u8;
            out[5..7].copy_from_slice(&(package::MAX_CODE as u16).to_le_bytes());
            out[7..9].copy_from_slice(&(package::MAX_STACK as u16).to_le_bytes());
            out[9..13].copy_from_slice(&(if board { 4u32 * 1024 * 1024 } else { 0 }).to_le_bytes());
            out[13..17].copy_from_slice(
                &(if board {
                    520u32 * 1024
                } else {
                    16 * 1024 * 1024
                })
                .to_le_bytes(),
            );
            out[17..21].copy_from_slice(&CAPACITY.to_le_bytes());
            Ok(21)
        }
        (protocol::SECURITY_INFO, []) => {
            out[..2].copy_from_slice(&[u8::from(SIGNED), u8::from(scheduler.isolated())]);
            Ok(2)
        }
        (protocol::LIST, []) => {
            out[0] = 0;
            let mut end = 1;
            for app in store.list(work)?.into_iter().flatten() {
                metadata(app, &mut out[end..]);
                end += 30;
                out[0] += 1;
            }
            Ok(end)
        }
        (protocol::INSTALL, bytes) => {
            let app = parse_package(bytes).map_err(invalid)?.metadata;
            if scheduler.active(app.id) {
                return Err(12);
            }
            let installed = store.install(bytes, app, work)?;
            metadata(installed, out);
            Ok(30)
        }
        (protocol::TASK_START_WEIGHTED, []) => {
            out[..3].copy_from_slice(&[
                nrios_core::kernel::MIN_WEIGHT,
                nrios_core::kernel::MAX_WEIGHT,
                nrios_core::kernel::MAILBOX_CAPACITY as u8,
            ]);
            Ok(3)
        }
        (protocol::TASK_START_WEIGHTED, [a, b, c, d, weight]) => {
            if !nrios_core::kernel::valid_weight(*weight) {
                return Err(3);
            }
            if PROTECTED && !scheduler.isolated() {
                return Err(18);
            }
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            let package = store.load(id, work)?;
            scheduler.start_weighted(package, *weight).ok_or(12u8)?;
            Ok(tasks(scheduler, out))
        }
        (protocol::TASK_START_RECOVERABLE, []) => {
            out[0] = nrios_core::kernel::MAX_RESTARTS;
            Ok(1)
        }
        (protocol::TASK_START_RECOVERABLE, [a, b, c, d, weight, restarts]) => {
            if !nrios_core::kernel::valid_weight(*weight)
                || *restarts > nrios_core::kernel::MAX_RESTARTS
            {
                return Err(3);
            }
            if PROTECTED && !scheduler.isolated() {
                return Err(18);
            }
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            let package = store.load(id, work)?;
            scheduler
                .start_recoverable(package, *weight, *restarts)
                .ok_or(12u8)?;
            Ok(tasks(scheduler, out))
        }
        (op @ (protocol::TASK_PAUSE | protocol::TASK_RESUME), [a, b, c, d]) => {
            if op == protocol::TASK_RESUME && PROTECTED && !scheduler.isolated() {
                return Err(18);
            }
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            let changed = if op == protocol::TASK_PAUSE {
                scheduler.pause(id)
            } else {
                scheduler.resume(id)
            };
            changed.then(|| tasks(scheduler, out)).ok_or(8)
        }
        (protocol::EXPORT_PACKAGE, []) => {
            if SIGNED {
                return Err(13);
            }
            out[0] = 1;
            Ok(1)
        }
        (protocol::EXPORT_PACKAGE, [a, b, c, d, lo, hi]) => {
            if SIGNED {
                return Err(13);
            }
            let package = store.load(u32::from_le_bytes([*a, *b, *c, *d]), work)?;
            protocol::export_page(&package, u16::from_le_bytes([*lo, *hi]), out)
        }
        (protocol::TASK_LIST, []) => Ok(tasks(scheduler, out)),
        (
            op @ (protocol::REMOVE | protocol::RUN | protocol::TASK_START | protocol::TASK_STOP),
            [a, b, c, d],
        ) => {
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            if op == protocol::TASK_STOP {
                return scheduler.stop(id).then(|| tasks(scheduler, out)).ok_or(8);
            }
            if scheduler.active(id) {
                return Err(12);
            }
            if op == protocol::REMOVE {
                store.remove(id, work)?;
                return Ok(0);
            }
            if PROTECTED && !scheduler.isolated() {
                return Err(18);
            }
            let package = store.load(id, work)?;
            if op == protocol::TASK_START {
                scheduler.start(package).ok_or(12u8)?;
                return Ok(tasks(scheduler, out));
            }
            let result = scheduler.run(package)?;
            out[..4].copy_from_slice(&result.exit_code.to_le_bytes());
            out[4] = result.count as u8;
            for (i, event) in result.events[..result.count].iter().enumerate() {
                out[5 + 4 * i..9 + 4 * i].copy_from_slice(&event.to_le_bytes());
            }
            Ok(5 + 4 * result.count)
        }
        (
            protocol::INFO
            | protocol::LIST
            | protocol::REMOVE
            | protocol::RUN
            | protocol::TASK_LIST
            | protocol::TASK_START
            | protocol::TASK_START_WEIGHTED
            | protocol::TASK_START_RECOVERABLE
            | protocol::EXPORT_PACKAGE
            | protocol::TASK_PAUSE
            | protocol::TASK_RESUME
            | protocol::TASK_STOP
            | protocol::SECURITY_INFO,
            _,
        ) => Err(3),
        _ => Err(2),
    }
}

pub fn serve(
    mut uart: impl Serial,
    timer: MachineTimer,
    board: bool,
    mut extension: impl FnMut(&Frame<'_>, &mut [u8]) -> Option<Result<usize, u8>>,
) -> ! {
    unsafe extern "C" {
        static _sinative: u8;
        static mut _snative: u8;
        static mut _enative: u8;
    }
    unsafe {
        // Only hart 0 reaches the runtime. App dispatch owns all native RAM.
        asm!("csrci mstatus, 8", "csrw mie, zero", options(nostack));
        let base = addr_of_mut!(_snative);
        let length = addr_of_mut!(_enative).addr() - base.addr();
        copy_nonoverlapping(addr_of!(_sinative), base, length);
        asm!("fence rw, rw", ".word 0x0000100f", options(nostack));
    }
    #[cfg(feature = "pico2-flash")]
    let mut repository = Repository::new();
    #[cfg(feature = "pico2-flash")]
    let store = &mut repository;
    #[cfg(feature = "qemu-volatile")]
    let store = unsafe { &mut *addr_of_mut!(VOLATILE_STORAGE) };
    let mut work = Scratch::new();
    // Hazard3's custom M-mode enforcement bits must be clear before using
    // unlocked PMP deny rules. Preserve the boot configuration on failure.
    #[cfg(all(feature = "hazard3-board", feature = "protected-pmp"))]
    let pmp_allowed = {
        let machine_config: u32;
        unsafe { asm!("csrr {config}, 0xbd0", config = out(reg) machine_config, options(nostack)) };
        machine_config == 0
    };
    #[cfg(not(all(feature = "hazard3-board", feature = "protected-pmp")))]
    let pmp_allowed = true;
    let mut scheduler = Scheduler::new(
        timer,
        if PROTECTED && pmp_allowed {
            Access::RequiredPmp
        } else {
            Access::Trusted
        },
    );
    let mut decoder = BoundedDecoder::<{ INSTALL_LIMIT + 10 }>::new();
    let mut response = [0; MAX_RESPONSE];
    let mut encoded = [0; encoded_capacity(MAX_RESPONSE)];
    loop {
        match uart.receive() {
            Ok(Some(byte)) => {
                if let Some(frame) = decoder.push(byte) {
                    let operation = frame.operation;
                    let request = frame.request;
                    if operation & protocol::RESPONSE != 0 {
                        continue;
                    }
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
                                | protocol::SPI_TRANSFER
                                | protocol::BME280_SAMPLE
                                | protocol::SSD1306_SHOW
                        )
                    {
                        Err(13)
                    } else {
                        extension(&frame, &mut response[1..]).unwrap_or_else(|| {
                            command(
                                frame,
                                &mut response[1..],
                                store,
                                &mut work,
                                &mut scheduler,
                                board,
                            )
                        })
                    };
                    let length = match result {
                        Ok(n) => {
                            response[0] = 0;
                            n + 1
                        }
                        Err(status) => {
                            response[0] = status;
                            1
                        }
                    };
                    uart.send(protocol::encode_response(
                        operation,
                        request,
                        &response[..length],
                        &mut encoded,
                    ));
                }
            }
            Ok(None) => scheduler.step(),
            Err(()) => decoder.reset(),
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        unsafe { asm!("wfi", options(nostack)) }
    }
}
