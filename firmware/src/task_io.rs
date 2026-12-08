use core::num::NonZeroU32;

use esp_storage::FlashStorage;
use nrios_core::{app_data, package::MAX_INSTALL, protocol};
use nrios_core::resources::{BusKey, BusLeases};

use crate::{DATA_REGION, installed_identities, bus, modules, native::TaskIo, policy, spi};

pub struct Io<'a> {
    pub gpio: &'a mut modules::Modules,
    pub leases: &'a mut BusLeases,
    pub i2c: Option<&'a mut bus::Bus>,
    pub spi: Option<&'a mut spi::Bus>,
    pub events: Option<&'a mut nrios_core::event_stream::Ring>,
    pub data: Option<(&'a mut FlashStorage<'static>, &'a mut app_data::Registry)>,
}

// A no-op assembly label in the opt-in development emulator image only.
// The register snapshot describes a scheduler-owned copy, before its timer
// is armed. It neither halts the core nor exposes addresses on the wire.
#[cfg(all(feature = "qemu-app-debug", not(feature = "signed-apps")))]
core::arch::global_asm!(
    ".pushsection .text.nrios_qemu_app_loaded, \"ax\", @progbits",
    ".balign 4",
    ".global nrios_qemu_app_loaded",
    ".type nrios_qemu_app_loaded, @function",
    "nrios_qemu_app_loaded:",
    ".option push",
    ".option norvc",
    "ret",
    ".option pop",
    ".size nrios_qemu_app_loaded, . - nrios_qemu_app_loaded",
    ".popsection",
);

#[cfg(all(feature = "qemu-app-debug", not(feature = "signed-apps")))]
unsafe extern "C" {
    fn nrios_qemu_app_loaded(architecture: u32, slot: u32, id: u32, version: u32, base: u32, length: u32, entry: u32);
}

impl TaskIo for Io<'_> {
    #[cfg(all(feature = "qemu-app-debug", not(feature = "signed-apps")))]
    fn debug_initial_dispatch(&mut self, [slot, id, version, base, length, entry]: [u32; 6]) {
        unsafe { nrios_qemu_app_loaded(u32::from(crate::TARGET.architecture()), slot, id, version, base, length, entry) }
    }

    fn pin_call(&mut self, operation: u32, app: u32, pin: u32, argument: u32) -> u32 {
        self.gpio.pin_call(operation, app, pin, argument)
    }

    #[inline(never)]
    fn data_call(&mut self, operation: u32, app: u32, key: u32, value: u32) -> (u32, u32) {
        if policy::SIGNED {
            return (3, 0);
        }
        if key as usize >= app_data::KEYS {
            return (1, 0);
        }
        let Some((flash, registry)) = self.data.as_mut() else {
            return (3, 0);
        };
        let mut scratch = [0; MAX_INSTALL];
        let Ok(installed) = installed_identities(flash, &mut scratch) else {
            return (5, 0);
        };
        let Some((slot, identity)) = installed.iter().enumerate()
            .find_map(|(slot, entry)| entry.filter(|id| id.app_id == app).map(|id| (slot, id)))
        else {
            return (3, 0);
        };
        if operation == 13 {
            return match registry.read(slot, identity, key as usize) {
                Ok(Some(value)) => (0, value),
                Ok(None) => (2, 0),
                Err(_) => (5, 0),
            };
        }
        let value = match operation {
            14 => Some(value),
            15 => None,
            _ => return (1, 0),
        };
        match registry.write(flash, DATA_REGION, slot, identity, key as usize, value) {
            Ok(()) => (0, 0),
            Err(app_data::Error::Quota) => (4, 0),
            Err(_) => (5, 0),
        }
    }

    fn record_event(&mut self, app: u32, version: u32, value: u32) {
        if let Some(events) = self.events.as_mut() {
            let uptime = esp_hal::time::Instant::now().duration_since_epoch().as_millis();
            events.push(app, version, uptime.min(u64::from(u32::MAX)) as u32, value);
        }
    }

    fn release_all(&mut self, app: u32) {
        self.gpio.release_for_task(app);
        if let Some(app) = NonZeroU32::new(app) {
            self.leases.release_all(app);
        }
    }

    fn bus_call(
        &mut self,
        operation: u32,
        app: u32,
        [first, second, data]: [u32; 3],
    ) -> (u32, u32) {
        if policy::SIGNED {
            return (3, 0);
        }
        let Some(app) = NonZeroU32::new(app) else {
            return (1, 0);
        };
        let write = data.to_le_bytes();
        let mut read = [0; 4];
        let result = match operation {
            9 | 10 => {
                let Some(key) = BusKey::from_wire(first, second) else {
                    return (1, 0);
                };
                // The host may be in the middle of a multi-packet transaction.
                if (matches!(key, BusKey::I2c(_)) && self.i2c.is_none())
                    || (key == BusKey::Spi && self.spi.is_none())
                {
                    return (2, 0);
                }
                let allowed = if operation == 9 {
                    self.leases.claim(key, app)
                } else {
                    self.leases.release(key, app)
                };
                return (if allowed { 0 } else { 2 }, 0);
            }
            11 => {
                let Some(key @ BusKey::I2c(address)) = BusKey::from_wire(1, first) else {
                    return (1, 0);
                };
                let (tx, rx) = ((second & 255) as usize, (second >> 8) as usize);
                if tx > 4 || rx > 4 || tx + rx == 0 {
                    return (1, 0);
                }
                if self.leases.owner(key) != Some(app) {
                    return (2, 0);
                }
                let Some(bus) = self.i2c.as_mut() else {
                    return (2, 0);
                };
                bus.exchange(address, &write[..tx], &mut read[..rx])
            }
            12 => {
                if first > 3 || !(1..=4).contains(&second) {
                    return (1, 0);
                }
                if self.leases.owner(BusKey::Spi) != Some(app) {
                    return (2, 0);
                }
                let Some(bus) = self.spi.as_mut() else {
                    return (2, 0);
                };
                bus.exchange(
                    first as u8,
                    &write[..second as usize],
                    &mut read[..second as usize],
                )
            }
            _ => return (1, 0),
        };
        match result {
            Ok(()) => (0, u32::from_le_bytes(read)),
            Err(16) if operation == 11 => (4, 0), // I²C address/device did not acknowledge.
            Err(17) if operation == 11 => (5, 0),
            Err(protocol::SPI_TIMEOUT) if operation == 12 => (5, 0),
            Err(_) => (6, 0),
        }
    }
}
