#![no_std]
#![no_main]

// Port bring-up, not a supported application target. Optional fixtures
// verify storage and a strictly allowlisted lifecycle.
#[cfg(any(feature = "p4-clic-selftest", feature = "p4-lifecycle-selftest"))]
mod p4_clic;
#[cfg(feature = "p4-storage-selftest")]
mod p4_storage;
#[cfg(all(feature = "p4-storage-selftest", feature = "signed-apps"))]
compile_error!("the unsigned P4 storage fixture is not a signed deployment profile");
#[cfg(all(feature = "p4-clic-selftest", feature = "p4-lifecycle-selftest"))]
compile_error!("select one P4 self-test at a time; both own SYSTIMER target 0");

use esp_hal::time::Instant;
use esp_hal::uart::{Config, Uart};
use esp_storage::FlashStorage;
use nrios_core::protocol::{self, Decoder, RESPONSE, encoded_capacity};

esp_bootloader_esp_idf::esp_app_desc!();

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut uart = Uart::new(peripherals.UART0, Config::default())
        .expect("UART0 configuration")
        .with_rx(peripherals.GPIO38)
        .with_tx(peripherals.GPIO37);
    let flash = FlashStorage::new(peripherals.FLASH);
    let capacity = flash.capacity() as u32;
    #[cfg(feature = "p4-storage-selftest")]
    let mut storage = p4_storage::Fixture::new(
        flash,
        #[cfg(feature = "p4-lifecycle-selftest")]
        p4_clic::Trial::new(peripherals.SYSTIMER),
    );
    #[cfg(feature = "p4-clic-selftest")]
    {
        use core::fmt::Write;
        let result = if p4_clic::selftest(peripherals.SYSTIMER) {
            "PASS"
        } else {
            "FAIL"
        };
        let _ = writeln!(uart, "NriOS P4 CLIC selftest: {result}");
    }

    let mut info = [0; 22];
    info[1..3].copy_from_slice(&protocol::ARCH_ESP32_P4.to_le_bytes());
    // ABI, slots, executable limits, and app storage stay zero. Report no
    // SRAM figure until this port can identify the supported configurations.
    info[10..14].copy_from_slice(&capacity.to_le_bytes());

    let mut decoder = Decoder::new();
    let mut last_input = Instant::now();
    let mut rx = [0; 64];
    let mut wire = [0; encoded_capacity(protocol::MAX_RESPONSE)];
    #[cfg(feature = "p4-storage-selftest")]
    let mut reply = [0; protocol::MAX_RESPONSE];
    loop {
        if !uart.read_ready() {
            core::hint::spin_loop();
            continue;
        }
        let now = Instant::now();
        if last_input.elapsed().as_millis() >= 750 {
            decoder.reset();
        }
        last_input = now;
        let Ok(count) = uart.read(&mut rx) else {
            decoder.reset();
            continue;
        };
        for &byte in &rx[..count] {
            let Some(frame) = decoder.push(byte) else {
                continue;
            };
            if frame.operation & RESPONSE != 0 {
                continue;
            }
            let response = if frame.operation == protocol::INFO && frame.payload.is_empty() {
                &info[..]
            } else {
                #[cfg(feature = "p4-storage-selftest")]
                {
                    let length = storage.command(&frame, &mut reply);
                    &reply[..length]
                }
                #[cfg(not(feature = "p4-storage-selftest"))]
                &[3][..]
            };
            let mut pending =
                protocol::encode_response(frame.operation, frame.request, response, &mut wire);
            while !pending.is_empty() {
                match uart.write(pending) {
                    Ok(written) if written != 0 => pending = &pending[written..],
                    _ => break,
                }
            }
        }
    }
}
