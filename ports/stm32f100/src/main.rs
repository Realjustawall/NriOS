#![no_std]
#![no_main]

#[cfg(all(feature = "protected-mpu", not(feature = "qemu-volatile")))]
compile_error!("STM32F100RB has no physical MPU. The protected profile is for QEMU only.");

#[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-modules"))]
mod clock;
#[cfg(not(feature = "qemu-volatile"))]
mod flash;
#[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-modules"))]
mod i2c;
#[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-modules"))]
mod modules;
#[path = "../../thumb/runtime.rs"]
mod runtime;
#[path = "../../thumb/stm32_ecm.rs"]
mod stm32_ecm;
#[path = "../../thumb/stm32_uart.rs"]
mod stm32_uart;

use core::ptr::{read_volatile, write_volatile};
use cortex_m_rt::entry;
use nrios_core::ecm;
use nrios_core::package::{self, Package, Target};

const TARGET: Target = Target::Stm32f100rb;
const SIGNED: bool = false;
#[cfg(feature = "qemu-flash-protection")]
const QEMU_FLASH_OPTIONS_RESET: [u32; 2] = [0, u32::MAX];

fn parse_package(bytes: &[u8]) -> Result<Package<'_>, package::Error> {
    Package::parse_for(bytes, TARGET)
}
const CODE: usize = TARGET.limits().0;
const STACK: usize = TARGET.limits().1;
const CORE_HZ: u32 = 8_000_000;
const UART: usize = 0x4001_3800;
const UART_CR1: usize = UART + 12;
const FLASH_BYTES: u32 = 131_072;
const RAM_BYTES: u32 = 8192;

#[cfg(not(feature = "qemu-volatile"))]
const CAPACITY: u32 = nrios_core::store::REGION_LEN;
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;

#[cfg(not(feature = "qemu-volatile"))]
fn open_store() -> nrios_core::store::Store<flash::Flash> {
    nrios_core::store::Store::new_with_parser(flash::Flash, 0, CAPACITY, parse_package, false)
        .expect("STM32 flash geometry")
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

fn reg_read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn reg_write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn ecm_report() -> ecm::Report {
    #[cfg(all(feature = "qemu-volatile", not(feature = "qemu-flash-protection")))]
    return ecm::Report::new(ecm::Source::Stm32F100Fixture);
    #[cfg(feature = "qemu-flash-protection")]
    {
        let [obr, wrpr] = stm32_ecm::fixture_registers();
        let mut report = ecm::stm32f100_options(obr, wrpr);
        report.source = ecm::Source::Stm32F100Fixture;
        report
    }
    #[cfg(not(feature = "qemu-volatile"))]
    {
        const FLASH_OBR: usize = 0x4002_201c;
        const FLASH_WRPR: usize = 0x4002_2020;
        ecm::stm32f100_options(reg_read(FLASH_OBR), reg_read(FLASH_WRPR))
    }
}

unsafe extern "C" {
    fn nrios_usart1_interrupt();
    fn DefaultHandler();
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".vector_table.interrupts")]
static __INTERRUPTS: [unsafe extern "C" fn(); 60] = {
    let mut vectors = [DefaultHandler as unsafe extern "C" fn(); 60];
    vectors[37] = nrios_usart1_interrupt;
    vectors
};

fn uart_init() {
    const APB2ENR: usize = 0x4002_1018;
    const GPIOA_CRH: usize = 0x4001_0804;
    reg_write(APB2ENR, reg_read(APB2ENR) | (1 << 14) | (1 << 2));
    reg_write(GPIOA_CRH, (reg_read(GPIOA_CRH) & !0xff0) | 0x4b0);
    reg_write(UART + 8, 69);
    reg_write(UART + 12, (1 << 13) | (1 << 3) | (1 << 2));
    reg_write(0xe000_e104, 1 << (37 - 32));
}

#[entry]
fn main() -> ! {
    uart_init();
    #[cfg(all(feature = "qemu-volatile", not(feature = "qemu-modules")))]
    runtime::serve(stm32_uart::Usart::<UART>, |frame, out| {
        stm32_ecm::command(frame, out, ecm_report)
    });
    #[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-modules"))]
    {
        let mut modules = modules::Modules::new();
        runtime::serve(stm32_uart::Usart::<UART>, |frame, out| {
            stm32_ecm::command(frame, out, ecm_report).or_else(|| modules.command(frame, out))
        })
    }
}
