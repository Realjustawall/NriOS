use crate::device::{PinOwner, Snapshot};
use nrios_core::resources::BusKey;

#[derive(Debug, PartialEq, Eq)]
pub enum Slots {
    Unsupported,
    Reported {
        used: usize,
        total: usize,
        free: usize,
    },
    Inconsistent {
        listed: usize,
        advertised: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Application {
    pub id: u32,
    pub version: u32,
    pub name: String,
    pub code_bytes: u16,
    pub stack_budget: u16,
    pub gpio_leases: Option<usize>,
    pub bus_leases: Option<usize>,
}

pub struct Report {
    pub slots: Slots,
    pub chip_flash: Option<u32>,
    pub chip_sram: Option<u32>,
    pub storage_region_bytes: Option<u32>,
    pub code_limit: Option<u16>,
    pub stack_limit: Option<u16>,
    pub code_bytes: u64,
    pub declared_stack_bytes: u64,
    pub applications: Vec<Application>,
}

impl Report {
    pub fn from_snapshot(snapshot: &Snapshot) -> Self {
        let total = usize::from(snapshot.info.slots);
        let used = snapshot.apps.len();
        let duplicates = snapshot.apps.iter().enumerate().any(|(index, app)| {
            snapshot.apps[..index]
                .iter()
                .any(|prior| prior.id == app.id)
        });
        let slots = if used > total || duplicates {
            Slots::Inconsistent {
                listed: used,
                advertised: total,
            }
        } else if total == 0 {
            Slots::Unsupported
        } else {
            Slots::Reported {
                used,
                total,
                free: total - used,
            }
        };
        let mut applications: Vec<_> = snapshot
            .apps
            .iter()
            .map(|app| Application {
                id: app.id,
                version: app.version,
                name: app.name.clone(),
                code_bytes: app.code_bytes,
                stack_budget: app.stack_bytes,
                gpio_leases: snapshot.ownership.as_ref().map(|report| {
                    report
                        .pins
                        .iter()
                        .filter(|(_, owner)| *owner == PinOwner::Application(app.id))
                        .count()
                }),
                bus_leases: snapshot.bus_ownership.as_ref().map(|report| {
                    report
                        .leases
                        .iter()
                        .filter(|(_, owner)| *owner == app.id)
                        .count()
                }),
            })
            .collect();
        applications.sort_by_key(|app| app.id);
        let nonzero32 = |number| (number != 0).then_some(number);
        let nonzero16 = |number| (number != 0).then_some(number);
        Self {
            slots,
            chip_flash: nonzero32(snapshot.info.flash),
            chip_sram: nonzero32(snapshot.info.sram),
            storage_region_bytes: nonzero32(snapshot.info.storage),
            code_limit: nonzero16(snapshot.info.code_bytes),
            stack_limit: nonzero16(snapshot.info.stack_bytes),
            code_bytes: applications
                .iter()
                .map(|app| u64::from(app.code_bytes))
                .sum(),
            declared_stack_bytes: applications
                .iter()
                .map(|app| u64::from(app.stack_budget))
                .sum(),
            applications,
        }
    }
}

pub fn pin_owner(owner: PinOwner) -> String {
    match owner {
        PinOwner::Free => "Free".into(),
        PinOwner::Management => "Management GPIO".into(),
        PinOwner::Pwm => "PWM".into(),
        PinOwner::Application(id) => format!("Application {id}"),
    }
}

pub fn endpoint(key: BusKey) -> String {
    match key {
        BusKey::I2c(address) => format!("I²C {address:#04x}"),
        BusKey::Spi => "SPI fixed CS".into(),
    }
}
