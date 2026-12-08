#![no_std]
#![no_main]

#[cfg(not(feature = "qemu-volatile"))]
mod flash;
#[cfg(not(feature = "qemu-volatile"))]
mod gpio;
#[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-modules"))]
mod modules;
#[path = "../../common/policy.rs"]
mod policy;
#[path = "../../thumb/runtime.rs"]
mod runtime;
#[path = "../../thumb/stm32_ecm.rs"]
mod stm32_ecm;
#[path = "../../thumb/stm32_uart.rs"]
mod stm32_uart;

use core::ptr::{read_volatile, write_volatile};
use cortex_m_rt::entry;
use nrios_core::ecm;
use nrios_core::package::Target;
use policy::{SIGNED, parse as parse_package};

const TARGET: Target = Target::Stm32f405;
const CODE: usize = TARGET.limits().0;
const STACK: usize = TARGET.limits().1;
const UART: usize = 0x4001_1000;
const UART_CR1: usize = UART + 12;
const FLASH_BYTES: u32 = 1024 * 1024;
#[cfg(feature = "qemu-flash-protection")]
const QEMU_FLASH_OPTIONS_RESET: [u32; 2] = [0x0fff_aa00, 0];

#[cfg(feature = "qemu-volatile")]
const CORE_HZ: u32 = 168_000_000;
#[cfg(not(feature = "qemu-volatile"))]
const CORE_HZ: u32 = 16_000_000;
#[cfg(feature = "qemu-volatile")]
const RAM_BYTES: u32 = 128 * 1024;
#[cfg(not(feature = "qemu-volatile"))]
const RAM_BYTES: u32 = 192 * 1024; // Includes 64 KiB CCM outside the firmware RAM region.
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;
#[cfg(not(feature = "qemu-volatile"))]
const CAPACITY: u32 = flash::CAPACITY;

#[cfg(not(feature = "qemu-volatile"))]
fn open_store() -> nrios_core::store::Store<flash::Flash> {
    nrios_core::store::Store::new_with_flash_geometry(
        flash::Flash,
        0,
        CAPACITY,
        parse_package,
        SIGNED,
        20,
    )
    .expect("STM32F405 sectors 8–11")
}

unsafe extern "C" {
    fn nrios_usart1_interrupt();
    fn DefaultHandler();
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".vector_table.interrupts")]
static __INTERRUPTS: [unsafe extern "C" fn(); 82] = {
    let mut vectors = [DefaultHandler as unsafe extern "C" fn(); 82];
    vectors[37] = nrios_usart1_interrupt;
    vectors
};

fn reg_read(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn reg_write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn ecm_report() -> ecm::Report {
    #[cfg(all(feature = "qemu-volatile", not(feature = "qemu-flash-protection")))]
    return ecm::Report::new(ecm::Source::Stm32F405Fixture);
    #[cfg(feature = "qemu-flash-protection")]
    {
        let [optcr, _] = stm32_ecm::fixture_registers();
        let mut report = ecm::stm32f405_options(optcr);
        report.source = ecm::Source::Stm32F405Fixture;
        report
    }
    #[cfg(not(feature = "qemu-volatile"))]
    {
        const FLASH_OPTCR: usize = 0x4002_3c14;
        ecm::stm32f405_options(reg_read(FLASH_OPTCR))
    }
}

fn uart_init() {
    const RCC_AHB1ENR: usize = 0x4002_3830;
    const RCC_APB2ENR: usize = 0x4002_3844;
    const GPIOA: usize = 0x4002_0000;
    const UART_PINS: u32 = (3 << 18) | (3 << 20);
    const UART_AF: u32 = (0xf << 4) | (0xf << 8);
    reg_write(RCC_AHB1ENR, reg_read(RCC_AHB1ENR) | 1);
    reg_write(RCC_APB2ENR, reg_read(RCC_APB2ENR) | (1 << 4));
    let _ = reg_read(RCC_APB2ENR); // Allow the peripheral clock gates to take effect.
    reg_write(
        GPIOA + 0x24,
        (reg_read(GPIOA + 0x24) & !UART_AF) | (7 << 4) | (7 << 8),
    );
    reg_write(
        GPIOA + 0x0c,
        (reg_read(GPIOA + 0x0c) & !UART_PINS) | (1 << 20),
    );
    reg_write(
        GPIOA,
        (reg_read(GPIOA) & !UART_PINS) | (2 << 18) | (2 << 20),
    );
    reg_write(UART + 8, (CORE_HZ + 57_600) / 115_200);
    reg_write(UART_CR1, (1 << 13) | (1 << 3) | (1 << 2));
    reg_write(0xe000_e104, 1 << (37 - 32));
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        cortex_m::asm::nop();
    }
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
        #[cfg(not(feature = "qemu-volatile"))]
        let mut gpio = gpio::Gpio::new();
        let mut modules = modules::Modules::new();
        runtime::serve(stm32_uart::Usart::<UART>, |frame, out| {
            if let Some(result) = stm32_ecm::command(frame, out, ecm_report) {
                return Some(result);
            }
            #[cfg(not(feature = "qemu-volatile"))]
            if let Some(result) = gpio.command(frame, out) {
                return Some(result);
            }
            modules.command(frame, out)
        });
    }
}
