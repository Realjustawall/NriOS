#![no_std]
#![no_main]

#[cfg(any(
    all(feature = "pico2", feature = "mps2"),
    not(any(feature = "pico2", feature = "mps2"))
))]
compile_error!("Select exactly one RP2350 firmware profile: pico2 or mps2.");

#[cfg(feature = "protected-pmp")]
compile_error!("Select protected-mpu for the ARM port.");

#[cfg(all(feature = "signed-apps", not(feature = "protected-mpu")))]
compile_error!("RP2350 signed applications require the protected MPU profile.");

#[cfg(all(
    feature = "signed-apps",
    feature = "pico2",
    not(feature = "pico2-flash")
))]
compile_error!("Physical RP2350 signed applications require persistent flash storage.");

#[cfg(not(any(feature = "qemu-volatile", feature = "pico2-flash")))]
compile_error!("Select volatile storage or the Pico 2 flash profile.");

#[cfg(all(feature = "qemu-volatile", feature = "pico2-flash"))]
compile_error!("Build pico2-flash with --no-default-features.");

#[cfg(feature = "pico2")]
mod board_io;
mod ecm;
#[cfg(feature = "pico2")]
use runtime::Serial;
#[cfg(feature = "pico2-flash")]
mod flash;
#[cfg(feature = "mps2")]
mod mps2;
#[cfg(feature = "pico2")]
mod pico2;
#[path = "../../common/policy.rs"]
mod policy;
#[path = "../../thumb/runtime.rs"]
mod runtime;

use nrios_core::package::Target;
use policy::{SIGNED, parse as parse_package};

const TARGET: Target = Target::Rp2350Arm;
const CODE: usize = TARGET.limits().0;
const STACK: usize = TARGET.limits().1;
const UART_CR1: usize = 0;
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;
#[cfg(feature = "pico2-flash")]
const CAPACITY: u32 = nrios_core::store::REGION_LEN;

#[cfg(feature = "pico2-flash")]
fn open_store() -> nrios_core::store::Store<flash::Flash> {
    flash::open_store(parse_package, SIGNED)
}

#[cfg(feature = "mps2")]
use mps2::{CORE_HZ, FLASH_BYTES, RAM_BYTES};
#[cfg(feature = "pico2")]
use pico2::{CORE_HZ, FLASH_BYTES, RAM_BYTES};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        cortex_m::asm::nop();
    }
}
