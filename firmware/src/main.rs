#![no_std]
#![no_main]

mod analog;
mod bus;
mod ecm;
mod modules;
mod native;
mod spi;
#[path = "../../ports/common/policy.rs"]
mod policy;

use esp_bootloader_esp_idf::partitions::{PARTITION_TABLE_MAX_LEN, read_partition_table};
use esp_hal::time::Instant;
use esp_hal::timer::systimer::SystemTimer;
use esp_hal::uart::{Config, Uart};
use esp_storage::FlashStorage;
use nrios_core::package::{self, MAX_CODE, MAX_INSTALL, MAX_STACK, Metadata, Target};
use nrios_core::protocol::{self, Decoder, Frame, MAX_RESPONSE, encoded_capacity};
use nrios_core::store::{self, REGION_LEN, SLOTS, Store};

esp_bootloader_esp_idf::esp_app_desc!();

const APP_REGION: u32 = 0x11_0000;
const FRAME_TIMEOUT_MS: u64 = 750;
#[cfg(feature = "esp32c3")]
const CHIP_SRAM_BYTES: u32 = 400 * 1024;
#[cfg(feature = "esp32c6")]
const CHIP_SRAM_BYTES: u32 = 512 * 1024;

#[cfg(feature = "esp32c3")]
const TARGET: Target = Target::Esp32C3;
#[cfg(feature = "esp32c6")]
const TARGET: Target = Target::Esp32C6;
struct Device {
    flash: FlashStorage<'static>,
    flash_size: u32,
    apps_available: bool,
    boot_storage_status: u8,
    gpio_available: bool,
    modules: modules::Modules,
    bus: bus::Bus,
    spi: spi::Bus,
    scheduler: native::Scheduler,
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let uart = Uart::new(peripherals.UART0, Config::default()).expect("UART0 configuration");
    #[cfg(feature = "esp32c3")]
    let mut uart = uart.with_rx(peripherals.GPIO20).with_tx(peripherals.GPIO21);
    #[cfg(feature = "esp32c6")]
    let mut uart = uart.with_rx(peripherals.GPIO17).with_tx(peripherals.GPIO16);
    let mut flash = FlashStorage::new(peripherals.FLASH);
    let flash_size = flash.capacity() as u32;
    let (apps_available, gpio_available, boot_storage_status) = match find_regions(&mut flash) {
        Ok((apps, gpio)) => (apps, gpio, if apps { 0 } else { 3 }),
        Err(status) => (false, false, status),
    };
    let registry = gpio_available
        .then(|| nrios_core::gpio::Registry::load(&mut flash, modules::BASE).ok())
        .flatten();
    let gpio = modules::Modules::new(
        peripherals.GPIO3,
        peripherals.GPIO10,
        peripherals.ADC1,
        peripherals.LEDC,
        #[cfg(feature = "esp32c6")]
        peripherals.GPIO0,
        #[cfg(feature = "esp32c6")]
        peripherals.GPIO22,
        registry,
    );
    let mut device = Device {
        flash,
        flash_size,
        apps_available,
        boot_storage_status,
        gpio_available,
        modules: gpio,
        #[cfg(feature = "esp32c3")]
        bus: bus::Bus::new(peripherals.I2C0, peripherals.GPIO4, peripherals.GPIO5),
        #[cfg(feature = "esp32c6")]
        bus: bus::Bus::new(peripherals.I2C0, peripherals.GPIO6, peripherals.GPIO7),
        #[cfg(feature = "esp32c3")]
        spi: spi::Bus::new(
            peripherals.GPIO6,
            peripherals.GPIO7,
            peripherals.GPIO0,
            peripherals.GPIO1,
        ),
        #[cfg(feature = "esp32c6")]
        spi: spi::Bus::new(
            peripherals.GPIO18,
            peripherals.GPIO19,
            peripherals.GPIO20,
            peripherals.GPIO21,
        ),
        scheduler: native::Scheduler::new(
            native::EspTimer::new(SystemTimer::new(peripherals.SYSTIMER).alarm0),
            native::Access::OpportunisticPmp,
        ),
    };
    let mut decoder = Decoder::new();
    let mut last_byte = Instant::now();
    let mut scratch = [0; MAX_INSTALL];
    let mut rx = [0; 64];
    let mut response = [0; MAX_RESPONSE];
    let mut wire = [0; encoded_capacity(MAX_RESPONSE)];

    loop {
        if uart.read_ready() {
            let now = Instant::now();
            if last_byte.elapsed().as_millis() >= FRAME_TIMEOUT_MS {
                decoder.reset();
            }
            last_byte = now;
            let count = match uart.read(&mut rx) {
                Ok(count) => count,
                Err(_) => {
                    decoder.reset();
                    continue;
                }
            };
            for &byte in &rx[..count] {
                if let Some(frame) = decoder.push(byte)
                    && frame.operation & protocol::RESPONSE == 0
                {
                    let length = handle(&frame, &mut device, &mut scratch, &mut response);
                    let mut pending = protocol::encode_response(
                        frame.operation,
                        frame.request,
                        &response[..length],
                        &mut wire,
                    );
                    while !pending.is_empty() {
                        match uart.write(pending) {
                            Ok(written) if written != 0 => pending = &pending[written..],
                            _ => break,
                        }
                    }
                }
            }
        }
        device.scheduler.step();
        core::hint::spin_loop();
    }
}

fn find_regions(flash: &mut FlashStorage<'static>) -> Result<(bool, bool), u8> {
    if esp_storage::flash_encryption() {
        return Err(1);
    }
    let mut table_data = [0; PARTITION_TABLE_MAX_LEN];
    let table = read_partition_table(flash, &mut table_data).map_err(|_| 2u8)?;
    let has_region = |base: u32, length: u32, subtype, label: &[u8]| {
        let mut matches = 0;
        if base + length > flash.capacity() as u32 {
            return false;
        }
        for partition in table.iter() {
            let start = partition.offset();
            let Some(end) = start.checked_add(partition.len()) else {
                return false;
            };
            if start < base + length && base < end {
                if start != base
                    || partition.len() != length
                    || partition.raw_type() != 0x40
                    || partition.raw_subtype() != subtype
                    || !partition.label().starts_with(label)
                    || partition.flags() != 0
                {
                    return false;
                }
                matches += 1;
            }
        }
        matches == 1
    };
    Ok((
        has_region(APP_REGION, REGION_LEN, 0, b"nrios-apps\0"),
        has_region(
            modules::BASE,
            nrios_core::gpio::REGION_LEN,
            1,
            b"nrios-gpio\0",
        ),
    ))
}

fn handle(
    frame: &Frame<'_>,
    device: &mut Device,
    scratch: &mut [u8; MAX_INSTALL],
    response: &mut [u8; MAX_RESPONSE],
) -> usize {
    match command(frame, device, scratch, response) {
        Ok(length) => {
            response[0] = 0;
            1 + length
        }
        Err(status) => {
            response[0] = status;
            1
        }
    }
}

fn command(
    frame: &Frame<'_>,
    device: &mut Device,
    scratch: &mut [u8; MAX_INSTALL],
    response: &mut [u8; MAX_RESPONSE],
) -> Result<usize, u8> {
    if frame.version != protocol::VERSION {
        return Err(1);
    }
    let payload = frame.payload;
    if frame.operation == protocol::INFO && payload.is_empty() {
        response[1..3].copy_from_slice(&TARGET.architecture().to_le_bytes());
        response[3..5].copy_from_slice(&package::ABI.to_le_bytes());
        response[5] = if device.apps_available {
            SLOTS as u8
        } else {
            0
        };
        response[6..8].copy_from_slice(&(MAX_CODE as u16).to_le_bytes());
        response[8..10].copy_from_slice(&(MAX_STACK as u16).to_le_bytes());
        response[10..14].copy_from_slice(&device.flash_size.to_le_bytes());
        response[14..18].copy_from_slice(&CHIP_SRAM_BYTES.to_le_bytes());
        response[18..22]
            .copy_from_slice(&(if device.apps_available { REGION_LEN } else { 0 }).to_le_bytes());
        return Ok(21);
    }
    if frame.operation == protocol::STORAGE_INFO && payload.is_empty() {
        response[1] = device.boot_storage_status;
        response[2] = u8::from(device.gpio_available);
        return Ok(2);
    }
    if frame.operation == protocol::SECURITY_INFO && payload.is_empty() {
        response[1] = u8::from(policy::SIGNED);
        response[2] = u8::from(device.scheduler.isolated());
        return Ok(2);
    }
    if frame.operation == protocol::ECM_INFO {
        if !payload.is_empty() {
            return Err(3);
        }
        let report = ecm::report().encode();
        response[1..1 + report.len()].copy_from_slice(&report);
        return Ok(report.len());
    }
    if let Some(report) = device.scheduler.fault_report(frame, &mut response[1..]) {
        return report;
    }
    if let Some(result) = device.bus.command(frame, &mut response[1..], || device.scheduler.step()) {
        return result;
    }
    if let Some(result) = device.spi.command(frame, &mut response[1..]) {
        return result;
    }
    if policy::SIGNED
        && matches!(
            frame.operation,
            protocol::REMOVE | protocol::GPIO_CONFIGURE | protocol::GPIO_WRITE
        )
    {
        return Err(13);
    }
    if matches!(
        frame.operation,
        protocol::GPIO_LIST | protocol::GPIO_CONFIGURE | protocol::GPIO_WRITE
            | protocol::PWM_INFO | protocol::PWM_WRITE | protocol::ADC_INFO | protocol::ADC_READ
    ) {
        return device.modules.command(
            &mut device.flash,
            frame.operation,
            payload,
            &mut response[1..],
        );
    }
    if frame.operation == protocol::TASK_LIST && payload.is_empty() {
        return Ok(task_list(&device.scheduler, &mut response[1..]));
    }
    if frame.operation == protocol::TASK_STOP && payload.len() == 4 {
        let id = u32::from_le_bytes(payload.try_into().map_err(|_| 3u8)?);
        if !device.scheduler.stop(id) {
            return Err(8);
        }
        return Ok(task_list(&device.scheduler, &mut response[1..]));
    }
    if !matches!(
        frame.operation,
        protocol::INFO
            | protocol::LIST
            | protocol::INSTALL
            | protocol::REMOVE
            | protocol::RUN
            | protocol::TASK_START
            | protocol::TASK_LIST
            | protocol::TASK_STOP
    ) {
        return Err(2);
    }
    if !device.apps_available {
        return Err(6);
    }
    let mut store = Store::new_with_parser(
        &mut device.flash,
        APP_REGION,
        REGION_LEN,
        policy::parse,
        policy::SIGNED,
    )
    .map_err(status)?;
    match frame.operation {
        protocol::LIST if payload.is_empty() => {
            let mut cursor = 2;
            for metadata in store.list(scratch).map_err(status)?.into_iter().flatten() {
                write_metadata(metadata, &mut response[cursor..cursor + 30]);
                cursor += 30;
            }
            response[1] = ((cursor - 2) / 30) as u8;
            Ok(cursor - 1)
        }
        protocol::INSTALL => {
            let incoming = policy::parse(payload)
                .map_err(|error| status(store::Error::InvalidPackage(error)))?;
            if device.scheduler.active(incoming.metadata.id) {
                return Err(12);
            }
            let metadata = store.install(payload, scratch).map_err(status)?;
            write_metadata(metadata, &mut response[1..31]);
            Ok(30)
        }
        protocol::REMOVE | protocol::RUN | protocol::TASK_START if payload.len() == 4 => {
            let id = u32::from_le_bytes(payload.try_into().map_err(|_| 3u8)?);
            if frame.operation == protocol::REMOVE {
                if device.scheduler.active(id) {
                    return Err(12);
                }
                store.remove(id, scratch).map_err(status)?;
                Ok(0)
            } else {
                let package = store.load(id, scratch).map_err(status)?;
                if frame.operation == protocol::TASK_START {
                    device.scheduler.start(package).ok_or(12u8)?;
                    return Ok(task_list(&device.scheduler, &mut response[1..]));
                }
                let result = device.scheduler.run(package)?;
                response[1..5].copy_from_slice(&result.exit_code.to_le_bytes());
                response[5] = result.count as u8;
                for (index, event) in result.events[..result.count].iter().enumerate() {
                    let start = 6 + index * 4;
                    response[start..start + 4].copy_from_slice(&event.to_le_bytes());
                }
                Ok(5 + result.count * 4)
            }
        }
        _ => Err(3),
    }
}

fn task_list(scheduler: &native::Scheduler, out: &mut [u8]) -> usize {
    let mut count = 0;
    out[1] = u8::from(scheduler.isolated());
    for task in scheduler.list() {
        let at = 2 + count * 28;
        let item = &mut out[at..at + 28];
        item[..4].copy_from_slice(&task.id.to_le_bytes());
        item[4] = task.state as u8;
        item[5..9].copy_from_slice(&task.exit_code.to_le_bytes());
        item[9..13].copy_from_slice(&task.cause.to_le_bytes());
        item[13..17].copy_from_slice(&task.pc.to_le_bytes());
        item[17..21].copy_from_slice(&task.address.to_le_bytes());
        item[21..23].copy_from_slice(&task.quanta.to_le_bytes());
        item[23] = u8::from(task.last_event.is_some());
        item[24..28].copy_from_slice(&task.last_event.unwrap_or_default().to_le_bytes());
        count += 1;
    }
    out[0] = count as u8;
    2 + count * 28
}

fn write_metadata(metadata: Metadata, out: &mut [u8]) {
    out[..4].copy_from_slice(&metadata.id.to_le_bytes());
    out[4..8].copy_from_slice(&metadata.version.to_le_bytes());
    out[8..10].copy_from_slice(&metadata.code_len.to_le_bytes());
    out[10..12].copy_from_slice(&metadata.entry.to_le_bytes());
    out[12..14].copy_from_slice(&metadata.stack.to_le_bytes());
    out[14..30].copy_from_slice(&metadata.name);
}

fn status(error: store::Error) -> u8 {
    match error {
        store::Error::Flash | store::Error::Layout | store::Error::Conflict => 6,
        store::Error::InvalidPackage(package::Error::Invalid) => 3,
        store::Error::InvalidPackage(package::Error::Incompatible) => 4,
        store::Error::InvalidPackage(package::Error::Integrity) => 5,
        store::Error::Full => 7,
        store::Error::Missing => 8,
        store::Error::GenerationExhausted => 9,
        store::Error::InvalidPackage(package::Error::Signature) => 13,
        store::Error::Rollback => 14,
    }
}
