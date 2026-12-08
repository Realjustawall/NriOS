#![no_std]
#![no_main]

// Model-only port. QEMU netduino2 supplies a 120 MHz sysclk and maps its
// USART1 to serial backend zero. GPIO mux, clock tree and flash programming
// are intentionally not configured; this is not physical-board firmware.

#[cfg(feature = "qemu-volatile")]
#[path = "../../thumb/runtime.rs"]
mod runtime;
#[cfg(feature = "qemu-volatile")]
#[path = "../../thumb/stm32_uart.rs"]
mod stm32_uart;

use core::ptr::write_volatile;
use cortex_m_rt::entry;
#[cfg(feature = "qemu-volatile")]
use nrios_core::package::{self, Package, Target};
#[cfg(not(feature = "qemu-volatile"))]
use nrios_core::protocol::{self, BoundedDecoder, encoded_capacity};

const UART: usize = 0x4001_1000;
const UART_CR1: usize = UART + 0x0c;
// Capacities of QEMU's modeled regions, not the physical STM32F205RFT6.
const FLASH_BYTES: u32 = 1_048_576;
const RAM_BYTES: u32 = 131_072;
#[cfg(feature = "qemu-volatile")]
const CORE_HZ: u32 = 120_000_000;
#[cfg(feature = "qemu-volatile")]
const TARGET: Target = Target::Stm32f205Qemu;
#[cfg(feature = "qemu-volatile")]
const CODE: usize = TARGET.limits().0;
#[cfg(feature = "qemu-volatile")]
const STACK: usize = TARGET.limits().1;
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;
#[cfg(feature = "qemu-volatile")]
const SIGNED: bool = false;

#[cfg(feature = "qemu-volatile")]
fn parse_package(bytes: &[u8]) -> Result<Package<'_>, package::Error> {
    Package::parse_for(bytes, TARGET)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

unsafe extern "C" {
    fn DefaultHandler();
    #[cfg(feature = "qemu-volatile")]
    fn nrios_usart1_interrupt();
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".vector_table.interrupts")]
static __INTERRUPTS: [unsafe extern "C" fn(); 81] = {
    #[allow(unused_mut)]
    let mut vectors = [DefaultHandler as unsafe extern "C" fn(); 81];
    #[cfg(feature = "qemu-volatile")]
    {
        vectors[37] = nrios_usart1_interrupt;
    }
    vectors
};

fn write(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn uart_init() {
    // RM0033 USART1 register offsets; the model does not emulate baud timing.
    write(UART + 8, 1042);
    write(UART_CR1, (1 << 13) | (1 << 3) | (1 << 2));
}

#[cfg(not(feature = "qemu-volatile"))]
fn probe() -> ! {
    let read = |address| unsafe { core::ptr::read_volatile(address as *const u32) };
    let mut decoder = BoundedDecoder::<64>::new();
    let mut payload = [0; 22];
    let mut wire = [0; encoded_capacity(protocol::MAX_RESPONSE)];
    loop {
        let status = read(UART);
        if status & (1 << 5) == 0 {
            continue;
        }
        let byte = read(UART + 4) as u8;
        if status & 0x0f != 0 {
            decoder.reset();
            continue;
        }
        let Some(frame) = decoder.push(byte) else {
            continue;
        };
        if frame.operation & protocol::RESPONSE != 0 {
            continue;
        }
        let size = if frame.version != protocol::VERSION {
            payload[0] = 1;
            1
        } else if frame.operation == protocol::INFO && frame.payload.is_empty() {
            payload.fill(0);
            payload[1..3].copy_from_slice(&nrios_core::package::ARCH_STM32F205_QEMU.to_le_bytes());
            payload[10..14].copy_from_slice(&FLASH_BYTES.to_le_bytes());
            payload[14..18].copy_from_slice(&RAM_BYTES.to_le_bytes());
            22
        } else {
            payload[0] = if frame.operation == protocol::INFO { 3 } else { 2 };
            1
        };
        for &byte in
            protocol::encode_response(frame.operation, frame.request, &payload[..size], &mut wire)
        {
            while read(UART) & (1 << 7) == 0 {}
            write(UART + 4, u32::from(byte));
        }
    }
}

#[entry]
fn main() -> ! {
    uart_init();
    #[cfg(feature = "qemu-volatile")]
    {
        // USART1 is IRQ 37 in the modeled Cortex-M3 NVIC.
        write(0xe000_e104, 1 << (37 - 32));
        runtime::serve(stm32_uart::Usart::<UART>, |_, _| None)
    }
    #[cfg(not(feature = "qemu-volatile"))]
    probe()
}
