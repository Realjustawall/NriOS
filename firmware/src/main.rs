#![no_std]
#![no_main]

mod analog;
mod bus;
mod ecm;
mod modules;
mod native;
#[path = "../../ports/common/policy.rs"]
mod policy;
mod spi;
mod task_io;

use esp_bootloader_esp_idf::partitions::{PARTITION_TABLE_MAX_LEN, read_partition_table};
use esp_hal::time::Instant;
use esp_hal::timer::systimer::SystemTimer;
use esp_hal::uart::{Config, Uart};
use esp_storage::FlashStorage;
use nrios_core::{app_data, autostart, event_stream, fault_log, tmp102_profile};
use nrios_core::module_settings;
use nrios_core::package::{self, MAX_CODE, MAX_INSTALL, MAX_STACK, Metadata, Target};
use nrios_core::protocol::{self, Decoder, Frame, MAX_RESPONSE, encoded_capacity};
use nrios_core::resources::{BusKey, BusLeases};
use nrios_core::store::{self, REGION_LEN, SLOTS, Store};

esp_bootloader_esp_idf::esp_app_desc!();

const APP_REGION: u32 = 0x11_0000;
const AUTOSTART_REGION: u32 = 0x11_6000;
const MODULE_REGION: u32 = 0x11_8000;
const DATA_REGION: u32 = 0x11_a000;
const FAULT_REGION: u32 = 0x11_c000;
const TMP102_REGION: u32 = 0x11_d000;
const FAULT_FLUSH_MS: u64 = 500;
const AUTOSTART_DELAY_MS: u64 = 3_000;
const BOOT_IDLE: u8 = 0;
const BOOT_PENDING: u8 = 1;
const BOOT_COMPLETED: u8 = 2;
const BOOT_SKIPPED: u8 = 3;
const BOOT_FAILED: u8 = 4;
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
    autostart: Option<autostart::Registry>,
    module_settings: Option<module_settings::Registry>,
    app_data: Option<app_data::Registry>,
    fault_journal: Option<fault_log::Journal>,
    tmp102_profile: Option<tmp102_profile::Journal>,
    event_stream: Option<event_stream::Ring>,
    pending_fault: Option<fault_log::Fault>,
    last_fault_flush: Instant,
    boot_plan: [Option<autostart::Rule>; SLOTS],
    boot_state: u8,
    modules: modules::Modules,
    bus_leases: BusLeases,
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
    let (
        apps_available,
        gpio_available,
        autostart_available,
        module_available,
        data_available,
        faults_available,
        tmp102_available,
        boot_storage_status,
    ) = match find_regions(&mut flash) {
        Ok((apps, gpio, boot, modules, data, faults, tmp102)) =>
            (apps, gpio, boot, modules, data, faults, tmp102, if apps { 0 } else { 3 }),
        Err(status) => (false, false, false, false, false, false, false, status),
    };
    let autostart = (apps_available && autostart_available && !policy::SIGNED)
        .then(|| autostart::Registry::load(&mut flash, AUTOSTART_REGION).ok())
        .flatten();
    let module_settings = (module_available && !policy::SIGNED)
        .then(|| module_settings::Registry::load(&mut flash, MODULE_REGION).ok())
        .flatten();
    let app_data = (apps_available && data_available && !policy::SIGNED)
        .then(|| app_data::Registry::load(&mut flash, DATA_REGION).ok()).flatten();
    let fault_journal = (cfg!(feature = "persist-faults") && !policy::SIGNED
        && apps_available && faults_available)
        .then(|| fault_log::Journal::load(&mut flash, FAULT_REGION).ok()).flatten();
    let tmp102_profile = (tmp102_available && !policy::SIGNED)
        .then(|| tmp102_profile::Journal::load(&mut flash, TMP102_REGION).ok()).flatten();
    let registry = gpio_available
        .then(|| nrios_core::gpio::Registry::load(&mut flash, modules::BASE).ok())
        .flatten();
    let event_stream = (cfg!(feature = "app-event-stream") && apps_available && !policy::SIGNED)
        .then(event_stream::Ring::default);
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
        autostart,
        module_settings,
        app_data,
        fault_journal,
        tmp102_profile,
        event_stream,
        pending_fault: None,
        last_fault_flush: Instant::now(),
        boot_plan: [None; SLOTS],
        boot_state: BOOT_IDLE,
        modules: gpio,
        bus_leases: BusLeases::default(),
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
        ).with_stack_observation(!policy::SIGNED),
    };
    let mut decoder = Decoder::new();
    let mut last_byte = Instant::now();
    let mut scratch = [0; MAX_INSTALL];
    if let Some(registry) = &device.autostart {
        match installed_identities(&mut device.flash, &mut scratch) {
            Ok(apps) => {
                device.boot_plan = registry.selected(apps);
                if device.boot_plan.iter().any(Option::is_some) {
                    device.boot_state = BOOT_PENDING;
                }
            }
            Err(_) => device.boot_state = BOOT_FAILED,
        }
    }
    let boot_window = Instant::now();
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
        if device.boot_state == BOOT_PENDING
            && boot_window.elapsed().as_millis() >= AUTOSTART_DELAY_MS
        {
            dispatch_autostart(&mut device, &mut scratch);
        }
        device.scheduler.step_with(&mut task_io::Io {
            gpio: &mut device.modules,
            leases: &mut device.bus_leases,
            i2c: Some(&mut device.bus),
            spi: Some(&mut device.spi),
            data: device.app_data.as_mut().map(|registry| (&mut device.flash, registry)),
            events: device.event_stream.as_mut(),
        });
        flush_faults(&mut device, !uart.read_ready() && last_byte.elapsed().as_millis() >= 20);
        core::hint::spin_loop();
    }
}

fn flush_faults(device: &mut Device, uart_idle: bool) {
    // All flash I/O is outside the task/trap/interrupt path, between dispatches.
    let Some(journal) = &mut device.fault_journal else { return };
    let (space, quota) = journal.remaining();
    if journal.failed() || space == 0 || quota == 0 { return }
    if let Some(fault) = device.scheduler.take_pending_fault() {
        device.pending_fault = Some(fault);
    }
    if uart_idle && device.last_fault_flush.elapsed().as_millis() >= FAULT_FLUSH_MS
        && let Some(fault) = device.pending_fault.take()
    {
        device.last_fault_flush = Instant::now();
        let _ = journal.append(&mut device.flash, FAULT_REGION, fault);
    }
}

fn find_regions(flash: &mut FlashStorage<'static>) -> Result<(bool, bool, bool, bool, bool, bool, bool), u8> {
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
        has_region(AUTOSTART_REGION, autostart::REGION_LEN, 2, b"nrios-boot\0"),
        has_region(
            MODULE_REGION,
            module_settings::REGION_LEN,
            3,
            b"nrios-module\0",
        ),
        has_region(DATA_REGION, app_data::REGION_LEN, 4, b"nrios-data\0"),
        has_region(FAULT_REGION, fault_log::REGION_LEN, 5, b"nrios-faults\0"),
        has_region(TMP102_REGION, tmp102_profile::REGION_LEN, 6, b"nrios-tmp102\0"),
    ))
}

fn installed_identities(
    flash: &mut FlashStorage<'static>,
    scratch: &mut [u8; MAX_INSTALL],
) -> Result<[Option<store::Identity>; SLOTS], u8> {
    Store::new_with_parser(flash, APP_REGION, REGION_LEN, policy::parse, policy::SIGNED)
        .and_then(|mut store| store.identities(scratch))
        .map_err(status)
}

fn dispatch_autostart(device: &mut Device, scratch: &mut [u8; MAX_INSTALL]) {
    let Some(registry) = &device.autostart else {
        return;
    };
    let Ok(installed) = installed_identities(&mut device.flash, scratch) else {
        device.boot_state = BOOT_FAILED;
        return;
    };
    let selected = registry.selected(installed);
    let Ok(mut store) = Store::new_with_parser(
        &mut device.flash,
        APP_REGION,
        REGION_LEN,
        policy::parse,
        policy::SIGNED,
    ) else {
        device.boot_state = BOOT_FAILED;
        return;
    };
    let mut failed = false;
    for (before, current) in device.boot_plan.iter().zip(selected) {
        let Some(rule) = current.filter(|entry| Some(*entry) == *before) else {
            continue;
        };
        let id = rule.identity.app_id;
        if device.scheduler.active(id) {
            continue;
        }
        match store.load(id, scratch) {
            Ok(package) => failed |= device.scheduler.start_recoverable(package, nrios_core::kernel::MIN_WEIGHT, rule.retries).is_none(),
            Err(_) => failed = true,
        }
    }
    device.boot_state = if failed { BOOT_FAILED } else { BOOT_COMPLETED };
}

fn autostart_command(
    device: &mut Device,
    scratch: &mut [u8; MAX_INSTALL],
    frame: &Frame<'_>,
    out: &mut [u8],
) -> Result<usize, u8> {
    if policy::SIGNED {
        return Err(13);
    }
    let registry = device.autostart.as_mut().ok_or(6u8)?;
    let installed = installed_identities(&mut device.flash, scratch)?;
    let mut selected = registry.selected(installed);
    match (frame.operation, frame.payload) {
        (protocol::AUTOSTART_LIST, []) => {}
        (protocol::AUTOSTART_SET, [a, b, c, d, enable @ 0..=1]) => {
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            let (index, identity) = installed
                .iter()
                .enumerate()
                .find_map(|(i, entry)| entry.filter(|item| item.app_id == id).map(|item| (i, item)))
                .ok_or(8u8)?;
            selected[index] = if *enable == 1 {
                selected[index].or(Some(autostart::Rule { identity, retries: 0 }))
            } else {
                None
            };
            registry
                .save(&mut device.flash, AUTOSTART_REGION, selected)
                .map_err(|_| 6u8)?;
        }
        (protocol::BOOT_RETRY_LIST, []) => {}
        (protocol::BOOT_RETRY_SET, payload) if payload.len() == protocol::BOOT_RETRY_RECORD => {
            let id = u32::from_le_bytes(payload[..4].try_into().unwrap());
            let generation = u32::from_le_bytes(payload[4..8].try_into().unwrap());
            let tag = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            let retries = payload[12];
            if retries > nrios_core::kernel::MAX_RESTARTS {
                return Err(3);
            }
            let rule = selected.iter_mut().flatten()
                .find(|rule| rule.identity == (store::Identity { app_id: id, generation, tag }))
                .ok_or(8u8)?;
            rule.retries = retries;
            registry.save(&mut device.flash, AUTOSTART_REGION, selected).map_err(|_| 6u8)?;
        }
        (protocol::AUTOSTART_SKIP, []) => {
            if device.boot_state != BOOT_PENDING {
                return Err(12);
            }
            device.boot_state = BOOT_SKIPPED;
        }
        _ => return Err(3),
    }
    out[0] = device.boot_state;
    let mut end = 2;
    let mut count = 0;
    for rule in selected.into_iter().flatten() {
        let identity = rule.identity;
        out[end..end + 4].copy_from_slice(&identity.app_id.to_le_bytes());
        end += 4;
        if matches!(frame.operation, protocol::BOOT_RETRY_LIST | protocol::BOOT_RETRY_SET) {
            out[end..end + 4].copy_from_slice(&identity.generation.to_le_bytes());
            out[end + 4..end + 8].copy_from_slice(&identity.tag.to_le_bytes());
            out[end + 8] = rule.retries;
            end += 9;
        }
        count += 1;
    }
    out[1] = count;
    Ok(end)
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
    if matches!(
        frame.operation,
        protocol::MODULE_SETTINGS | protocol::MODULE_SETTINGS_SET
    ) {
        if policy::SIGNED {
            return Err(13);
        }
        let registry = device.module_settings.as_mut().ok_or(6u8)?;
        match (frame.operation, frame.payload) {
            (protocol::MODULE_SETTINGS, []) => {}
            (protocol::MODULE_SETTINGS_SET, &[flags, bme, ssd]) => {
                let settings = module_settings::Settings::decode([flags, bme, ssd]).ok_or(3u8)?;
                registry
                    .save(&mut device.flash, MODULE_REGION, settings)
                    .map_err(|error| {
                        if error == module_settings::Error::Exhausted {
                            9u8
                        } else {
                            6u8
                        }
                    })?;
            }
            _ => return Err(3),
        }
        response[1..4].copy_from_slice(&registry.settings.bytes());
        response[4] = 0;
        response[5..9].copy_from_slice(&registry.generation.to_le_bytes());
        return Ok(8);
    }

    // Route the saved-address operations through the same lease checks and
    // validated module handlers as the explicit-address commands.
    let mut translated = [0; 35];
    let mapped;
    let frame = if matches!(
        frame.operation,
        protocol::BME280_SAMPLE_SAVED | protocol::SSD1306_SHOW_SAVED
    ) {
        if policy::SIGNED {
            return Err(13);
        }
        let settings = device.module_settings.as_ref().ok_or(6u8)?.settings;
        let (operation, address) = match frame.operation {
            protocol::BME280_SAMPLE_SAVED if frame.payload.is_empty() => {
                (protocol::BME280_SAMPLE, settings.bme_address())
            }
            protocol::SSD1306_SHOW_SAVED if (2..=34).contains(&frame.payload.len()) => {
                (protocol::SSD1306_SHOW, settings.ssd_address())
            }
            _ => return Err(3),
        };
        translated[0] = address.ok_or(protocol::MODULE_DISABLED)?;
        translated[1..1 + frame.payload.len()].copy_from_slice(frame.payload);
        mapped = Frame {
            version: frame.version,
            request: frame.request,
            operation,
            payload: &translated[..1 + frame.payload.len()],
        };
        &mapped
    } else {
        frame
    };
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
    if matches!(
        frame.operation,
        protocol::AUTOSTART_LIST | protocol::AUTOSTART_SET | protocol::AUTOSTART_SKIP
            | protocol::BOOT_RETRY_LIST | protocol::BOOT_RETRY_SET
    ) {
        return autostart_command(device, scratch, frame, &mut response[1..]);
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
    if frame.operation == protocol::I2C_MODULE_CATALOG {
        if policy::SIGNED { return Err(13); }
        if !payload.is_empty() { return Err(3); }
        return nrios_core::i2c_modules::catalog(&mut response[1..], device.module_settings.is_some()).ok_or(3);
    }
    if frame.operation == protocol::TMP102_PROFILE {
        if policy::SIGNED { return Err(13); }
        let journal = device.tmp102_profile.as_mut().ok_or(6u8)?;
        match payload {
            [] => {}
            &[enabled, address] => {
                let profile = tmp102_profile::Profile::from_bytes([enabled, address]).ok_or(3u8)?;
                if device.bus_leases.owner(BusKey::I2c(address)).is_some() { return Err(29); }
                journal.save(&mut device.flash, TMP102_REGION, profile).map_err(|error| {
                    if error == tmp102_profile::Error::Full { 9u8 } else { 6u8 }
                })?;
            }
            _ => return Err(3),
        }
        let report = journal.report().map_err(|_| 6u8)?;
        response[1..7].copy_from_slice(&report);
        return Ok(report.len());
    }
    if matches!(frame.operation, protocol::I2C_MODULE_TEMPERATURE | protocol::TMP102_SAMPLE_SAVED) {
        let saved;
        let payload = if frame.operation == protocol::TMP102_SAMPLE_SAVED {
            if policy::SIGNED { return Err(13); }
            if !payload.is_empty() { return Err(3); }
            let profile = device.tmp102_profile.as_ref().ok_or(6u8)?.profile().map_err(|_| 6u8)?;
            if !profile.enabled { return Err(protocol::MODULE_DISABLED); }
            saved = [nrios_core::i2c_modules::Chip::Tmp102 as u8, profile.address];
            &saved
        } else {
            payload
        };
        let (address, temperature) = nrios_core::i2c_modules::read_tmp102(
            payload, policy::SIGNED, &device.bus_leases,
            |address, write, read| device.bus.exchange(address, write, read),
        )?;
        response[1..3].copy_from_slice(&[nrios_core::i2c_modules::Chip::Tmp102 as u8, address]);
        response[3..6].copy_from_slice(&temperature.bytes());
        return Ok(5);
    }
    if frame.operation == protocol::BUS_OWNERS {
        if !payload.is_empty() {
            return Err(3);
        }
        response[1..4].copy_from_slice(&[u8::from(!policy::SIGNED), BusLeases::CAPACITY, 0]);
        let mut end = 4;
        for (bus, owner) in device.bus_leases.iter() {
            response[end..end + 2].copy_from_slice(&bus.bytes());
            response[end + 2..end + 6].copy_from_slice(&owner.get().to_le_bytes());
            response[3] += 1;
            end += 6;
        }
        return Ok(end - 1);
    }
    if !policy::SIGNED {
        let key = match (frame.operation, payload.first()) {
            (
                protocol::I2C_TRANSFER | protocol::BME280_SAMPLE | protocol::SSD1306_SHOW,
                Some(&address),
            ) => BusKey::from_wire(1, u32::from(address)),
            (protocol::SPI_TRANSFER, _) => Some(BusKey::Spi),
            _ => None,
        };
        if key.is_some_and(|key| device.bus_leases.owner(key).is_some()) {
            return Err(protocol::BUS_LEASE_BUSY);
        }
    }
    if let Some(result) = device.bus.command(frame, &mut response[1..], || {
        device.scheduler.step_with(&mut task_io::Io {
            gpio: &mut device.modules,
            leases: &mut device.bus_leases,
            i2c: None,
            spi: None,
            data: None,
            events: device.event_stream.as_mut(),
        });
    }) {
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
        protocol::GPIO_LIST
            | protocol::GPIO_CONFIGURE
            | protocol::GPIO_WRITE
            | protocol::GPIO_OWNERS
            | protocol::PWM_INFO
            | protocol::PWM_WRITE
            | protocol::ADC_INFO
            | protocol::ADC_READ
    ) {
        return device.modules.command(
            &mut device.flash,
            frame.operation,
            payload,
            &mut response[1..],
        );
    }
    if matches!(
        frame.operation,
        protocol::TASK_START_WEIGHTED | protocol::TASK_START_RECOVERABLE
    ) {
        let recoverable = frame.operation == protocol::TASK_START_RECOVERABLE;
        if payload.is_empty() {
            if recoverable {
                response[1] = nrios_core::kernel::MAX_RESTARTS;
                return Ok(1);
            }
            response[1..4].copy_from_slice(&[
                nrios_core::kernel::MIN_WEIGHT,
                nrios_core::kernel::MAX_WEIGHT,
                nrios_core::kernel::MAILBOX_CAPACITY as u8,
            ]);
            return Ok(3);
        }
        let (a, b, c, d, weight, restarts) = match (recoverable, payload) {
            (false, &[a, b, c, d, weight]) => (a, b, c, d, weight, 0),
            (true, &[a, b, c, d, weight, restarts]) => (a, b, c, d, weight, restarts),
            _ => return Err(3),
        };
        if !nrios_core::kernel::valid_weight(weight) || restarts > nrios_core::kernel::MAX_RESTARTS
        {
            return Err(3);
        }
        if !device.apps_available {
            return Err(6);
        }
        let id = u32::from_le_bytes([a, b, c, d]);
        let mut store = Store::new_with_parser(
            &mut device.flash,
            APP_REGION,
            REGION_LEN,
            policy::parse,
            policy::SIGNED,
        )
        .map_err(status)?;
        let package = store.load(id, scratch).map_err(status)?;
        device
            .scheduler
            .start_recoverable(package, weight, restarts)
            .ok_or(12u8)?;
        return Ok(task_list(&device.scheduler, &mut response[1..]));
    }
    if frame.operation == protocol::EXPORT_PACKAGE {
        if policy::SIGNED {
            return Err(13);
        }
        if payload.is_empty() {
            response[1] = 1;
            return Ok(1);
        }
        let [a, b, c, d, lo, hi] = *payload else {
            return Err(3);
        };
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
        let package = store
            .load(u32::from_le_bytes([a, b, c, d]), scratch)
            .map_err(status)?;
        return protocol::export_page(&package, u16::from_le_bytes([lo, hi]), &mut response[1..]);
    }
    if frame.operation == protocol::TASK_STACK_USAGE {
        if !payload.is_empty() { return Err(3); }
        return device.scheduler.stack_report(&mut response[1..]);
    }
    if frame.operation == protocol::TASK_LIST && payload.is_empty() {
        return Ok(task_list(&device.scheduler, &mut response[1..]));
    }
    if matches!(
        frame.operation,
        protocol::TASK_STOP | protocol::TASK_PAUSE | protocol::TASK_RESUME
    ) {
        let id = u32::from_le_bytes(payload.try_into().map_err(|_| 3u8)?);
        let changed = match frame.operation {
            protocol::TASK_PAUSE => device.scheduler.pause(id),
            protocol::TASK_RESUME => device.scheduler.resume(id),
            _ => device.scheduler.stop(id),
        };
        if !changed {
            return Err(8);
        }
        if frame.operation == protocol::TASK_STOP {
            device.modules.release_for_task(id);
            if let Some(app) = core::num::NonZeroU32::new(id) {
                device.bus_leases.release_all(app);
            }
        }
        return Ok(task_list(&device.scheduler, &mut response[1..]));
    }
    if frame.operation == protocol::APP_EVENT_STREAM {
        if frame.payload.len() != 20 { return Err(3); }
        let stream = device.event_stream.as_mut().ok_or(6u8)?;
        let epoch = u64::from_le_bytes(frame.payload[..8].try_into().unwrap());
        let cursor = u32::from_le_bytes(frame.payload[8..12].try_into().unwrap());
        let proposal = u64::from_le_bytes(frame.payload[12..].try_into().unwrap());
        return stream.write_page(epoch, cursor, proposal, &mut response[1..]).ok_or(3);
    }
    if frame.operation == protocol::PERSISTED_FAULTS {
        if !frame.payload.is_empty() { return Err(3); }
        let journal = device.fault_journal.as_ref().ok_or(6u8)?;
        let (space, quota) = journal.remaining();
        response[1] = 1; // response schema
        response[2] = u8::from(device.pending_fault.is_some()) | (u8::from(journal.failed()) << 1);
        response[3..5].copy_from_slice(&space.to_le_bytes());
        response[5] = quota;
        let mut end = 7;
        for entry in journal.newest() {
            response[end..end + fault_log::WIRE_LEN].copy_from_slice(&entry.encode());
            end += fault_log::WIRE_LEN;
        }
        response[6] = ((end - 7) / fault_log::WIRE_LEN) as u8;
        return Ok(end - 1);
    }
    if frame.operation == protocol::APP_DATA_CAPS {
        if policy::SIGNED {
            return Err(13);
        }
        if !payload.is_empty() {
            return Err(3);
        }
        if device.app_data.is_none() {
            return Err(6);
        }
        response[1] = app_data::KEYS as u8;
        response[2] = app_data::WRITES_PER_SLOT_PER_BOOT;
        return Ok(2);
    }
    if frame.operation == protocol::APP_RENAME {
        return rename_command(device, scratch, payload, response);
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
                // The package borrows scratch, not the flash reference held by Store.
                drop(store);
                let result = device.scheduler.run_with(
                    package,
                    &mut task_io::Io {
                        gpio: &mut device.modules,
                        leases: &mut device.bus_leases,
                        i2c: Some(&mut device.bus),
                        spi: Some(&mut device.spi),
                        data: device.app_data.as_mut().map(|registry| (&mut device.flash, registry)),
                        events: device.event_stream.as_mut(),
                    },
                )?;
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

// Keep the second native-package buffer off the stack of unrelated commands.
#[inline(never)]
fn rename_command(
    device: &mut Device,
    scratch: &mut [u8; MAX_INSTALL],
    payload: &[u8],
    response: &mut [u8],
) -> Result<usize, u8> {
    if policy::SIGNED {
        return Err(13);
    }
    if !device.apps_available {
        return Err(6);
    }
    if payload.is_empty() {
        response[1] = 16;
        return Ok(1);
    }
    let id = payload.get(..4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())).ok_or(3u8)?;
    let mut store = Store::new_with_parser(
        &mut device.flash, APP_REGION, REGION_LEN, policy::parse, policy::SIGNED,
    ).map_err(status)?;
    if payload.len() == 4 {
        let (identity, metadata) = store.revision(id, scratch).map_err(status)?;
        response[1..5].copy_from_slice(&identity.app_id.to_le_bytes());
        response[5..9].copy_from_slice(&identity.generation.to_le_bytes());
        response[9..13].copy_from_slice(&identity.tag.to_le_bytes());
        write_metadata(metadata, &mut response[13..43]);
        return Ok(42);
    }
    if !(13..=28).contains(&payload.len()) {
        return Err(3);
    }
    if device.scheduler.active(id) {
        return Err(12);
    }
    let generation = u32::from_le_bytes(payload[4..8].try_into().unwrap());
    let tag = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    let token = store::Identity { app_id: id, generation, tag };
    let mut replacement = [0; MAX_INSTALL];
    let metadata = store.rename_unsigned(token, &payload[12..], scratch, &mut replacement)
        .map_err(status)?.ok_or(protocol::APP_REVISION_CHANGED)?;
    write_metadata(metadata, &mut response[1..31]);
    Ok(30)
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
