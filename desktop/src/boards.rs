use nrios_core::package::Target;

use crate::device::{Gpio, Snapshot};

pub const PRODUCT_DOC: &str =
    "https://www.raspberrypi.com/documentation/microcontrollers/pico-series.html";
pub const PINOUT: &str = "https://pip-assets.raspberrypi.com/categories/1005-raspberry-pi-pico-2/documents/RP-008301-DS-1-Pico-2-Pinout.pdf";
pub const MUX_DOC: &str =
    "https://www.raspberrypi.com/documentation/pico-sdk/hardware.html#gpio-function-select";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Board {
    Pico,
    Pico2,
}

pub struct Profile {
    pub chip: &'static str,
    pub processors: &'static str,
    pub sram_kib: u16,
    pub flash_mib: u8,
    pub max_mhz: u16,
    pub pio_state_machines: u8,
}

impl Board {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pico => "Raspberry Pi Pico / Pico H",
            Self::Pico2 => "Raspberry Pi Pico 2 / Pico 2 with headers",
        }
    }

    pub fn profile(self) -> Profile {
        match self {
            Self::Pico => Profile {
                chip: "RP2040",
                processors: "Dual Cortex-M0+",
                sram_kib: 264,
                flash_mib: 2,
                max_mhz: 133,
                pio_state_machines: 8,
            },
            Self::Pico2 => Profile {
                chip: "RP2350",
                processors: "Dual Cortex-M33 or dual Hazard3",
                sram_kib: 520,
                flash_mib: 4,
                max_mhz: 150,
                pio_state_machines: 12,
            },
        }
    }

    pub fn accepts(self, target: Target) -> bool {
        matches!(
            (self, target),
            (Self::Pico, Target::Rp2040) | (Self::Pico2, Target::Rp2350Arm | Target::Rp2350Riscv)
        )
    }

    pub fn overlay(self, snapshot: Option<&Snapshot>) -> Option<&Snapshot> {
        snapshot.filter(|snapshot| {
            snapshot
                .info
                .target()
                .is_some_and(|target| self.accepts(target))
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pin {
    Gpio(u8),
    Ground(bool),
    Power(&'static str),
    Control(&'static str),
    Reference,
}

impl Pin {
    pub fn label(self) -> String {
        match self {
            Self::Gpio(gpio) => format!("GP{gpio}"),
            Self::Ground(false) => "GND".into(),
            Self::Ground(true) => "AGND".into(),
            Self::Power(name) | Self::Control(name) => name.into(),
            Self::Reference => "ADC_VREF".into(),
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Self::Gpio(_) => "GPIO",
            Self::Ground(_) => "Ground",
            Self::Power(_) => "Power",
            Self::Control(_) => "Board control",
            Self::Reference => "Analog reference",
        }
    }
}

use Pin::{Control, Gpio as GP, Ground, Power, Reference};
const GND: Pin = Ground(false);
const HEADER: [Pin; 40] = [
    GP(0),
    GP(1),
    GND,
    GP(2),
    GP(3),
    GP(4),
    GP(5),
    GND,
    GP(6),
    GP(7),
    GP(8),
    GP(9),
    GND,
    GP(10),
    GP(11),
    GP(12),
    GP(13),
    GND,
    GP(14),
    GP(15),
    GP(16),
    GP(17),
    GND,
    GP(18),
    GP(19),
    GP(20),
    GP(21),
    GND,
    GP(22),
    Control("RUN"),
    GP(26),
    GP(27),
    Ground(true),
    GP(28),
    Reference,
    Power("3V3(OUT)"),
    Control("3V3_EN"),
    GND,
    Power("VSYS"),
    Power("VBUS"),
];

pub fn pin(position: u8) -> Option<Pin> {
    position
        .checked_sub(1)
        .and_then(|i| HEADER.get(usize::from(i)))
        .copied()
}

/// A documented subset of silicon mux roles. These are capabilities, not assignments.
pub fn alternate_roles(gpio: u8) -> Vec<String> {
    let uart = u8::from(matches!((gpio / 4) % 4, 1 | 2));
    let spi = (gpio / 8) % 2;
    let i2c = (gpio / 2) % 2;
    let mut roles = vec![
        format!(
            "UART{uart} {}",
            ["TX", "RX", "CTS", "RTS"][usize::from(gpio % 4)]
        ),
        format!(
            "SPI{spi} {}",
            ["RX", "CSn", "SCK", "TX"][usize::from(gpio % 4)]
        ),
        format!(
            "I²C{i2c} {}",
            if gpio.is_multiple_of(2) { "SDA" } else { "SCL" }
        ),
        "PWM".into(),
    ];
    if (26..=28).contains(&gpio) {
        roles.push(format!("ADC{}", gpio - 26));
    }
    roles
}

/// Derive a pin overlay only from properties the connected firmware reported.
pub fn runtime_roles(gpio: u8, snapshot: &Snapshot) -> Vec<String> {
    let mut roles = Vec::new();
    if let Some((_, owner)) = snapshot
        .ownership
        .as_ref()
        .and_then(|owners| owners.pins.iter().find(|(pin, _)| *pin == gpio))
    {
        roles.push(format!(
            "GPIO owner: {}",
            crate::resources::pin_owner(*owner)
        ));
    } else if let Gpio::Supported(pins) = &snapshot.gpio
        && let Some(pin) = pins.iter().find(|pin| pin.number == gpio)
    {
        roles.push(format!(
            "Managed GPIO: {:?} (owner not reported)",
            pin.config.mode
        ));
    }
    if let Some(bus) = snapshot.i2c {
        for (number, role) in [(bus.sda, "SDA"), (bus.scl, "SCL")] {
            if number == gpio {
                roles.push(format!("Reported I²C {role}"));
            }
        }
    }
    if let Some(bus) = snapshot.spi {
        for (number, role) in [
            (bus.sck, "SCK"),
            (bus.mosi, "MOSI"),
            (bus.miso, "MISO"),
            (bus.cs, "CS"),
        ] {
            if number == gpio {
                roles.push(format!("Reported SPI {role}"));
            }
        }
    }
    if let Some(pwm) = snapshot.pwm.filter(|pwm| pwm.pin == gpio) {
        roles.push(format!(
            "Reported PWM: {}",
            if pwm.active { "active" } else { "inactive" }
        ));
    }
    if let Some(adc) = snapshot.adc.filter(|adc| adc.pin == gpio) {
        roles.push(format!("Reported ADC: {} bits", adc.bits));
    }
    roles
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn header_is_physical_and_not_a_gpio_index() {
        let gpios: BTreeSet<_> = (1..=40)
            .filter_map(|position| match pin(position) {
                Some(GP(gpio)) => Some(gpio),
                _ => None,
            })
            .collect();
        assert_eq!(gpios, (0..=22).chain(26..=28).collect());
        assert_eq!(pin(6), Some(GP(4)));
        assert_eq!(pin(21), Some(GP(16)));
        assert_eq!(pin(25), Some(GP(19)));
        assert_eq!(pin(30), Some(Control("RUN")));
        assert_eq!(pin(31), Some(GP(26)));
        assert_eq!(pin(33), Some(Ground(true)));
        assert_eq!(pin(35), Some(Reference));
        assert_eq!(pin(40), Some(Power("VBUS")));
        assert_eq!(pin(0), None);
        assert_eq!(pin(41), None);
    }

    #[test]
    fn fixed_mux_subset_and_target_compatibility() {
        assert_eq!(alternate_roles(4)[..3], ["UART1 TX", "SPI0 RX", "I²C0 SDA"]);
        assert_eq!(
            alternate_roles(11)[..3],
            ["UART1 RTS", "SPI1 TX", "I²C1 SCL"]
        );
        assert!(alternate_roles(28).contains(&"ADC2".into()));
        assert!(Board::Pico.accepts(Target::Rp2040));
        assert!(!Board::Pico.accepts(Target::Rp2350Arm));
        assert!(Board::Pico2.accepts(Target::Rp2350Arm));
        assert!(Board::Pico2.accepts(Target::Rp2350Riscv));
        assert!(!Board::Pico2.accepts(Target::Esp32C3));
        assert!(Board::Pico.overlay(None).is_none());
    }
}
