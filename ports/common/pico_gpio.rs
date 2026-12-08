use super::hal::gpio::{DynFunction, DynPinId, DynPullType, DynSioConfig, Pin};
use embedded_hal::digital::InputPin;
use nrios_core::gpio::{Config, Mode, Pull};
use nrios_core::protocol::{self, Frame};

#[cfg(not(feature = "qemu-volatile"))]
use nrios_core::gpio::Registry;

const PINS: [u8; 2] = [15, 25];
#[cfg(not(feature = "qemu-volatile"))]
const BASE: u32 = nrios_core::store::REGION_LEN;

pub type GpioPin = Pin<DynPinId, DynFunction, DynPullType>;

pub struct Gpio {
    pins: [GpioPin; 2],
    configs: [Config; 2],
    #[cfg(not(feature = "qemu-volatile"))]
    registry: Option<Registry>,
}

impl Gpio {
    pub fn new(pins: [GpioPin; 2]) -> Self {
        #[cfg(not(feature = "qemu-volatile"))]
        let registry = if crate::SIGNED {
            None
        } else {
            Registry::load(&mut crate::flash::Flash, BASE).ok()
        };
        #[cfg(not(feature = "qemu-volatile"))]
        let configs = registry.map(|saved| *saved.configs()).unwrap_or_default();
        #[cfg(feature = "qemu-volatile")]
        let configs = [Config::default(); 2];
        let mut gpio = Self {
            pins,
            configs,
            #[cfg(not(feature = "qemu-volatile"))]
            registry,
        };
        for index in 0..PINS.len() {
            gpio.apply(index);
        }
        gpio
    }

    fn set_latch(index: usize, high: bool) {
        // Only the two pins owned by this controller are addressed.
        let sio = unsafe { &*super::hal::pac::SIO::ptr() };
        let mask = 1u32 << PINS[index];
        if high {
            sio.gpio_out_set().write(|w| unsafe { w.bits(mask) });
        } else {
            sio.gpio_out_clr().write(|w| unsafe { w.bits(mask) });
        }
    }

    fn apply(&mut self, index: usize) {
        let config = self.configs[index];
        let pin = &mut self.pins[index];
        let pull = match config.pull {
            Pull::Floating => DynPullType::None,
            Pull::Up => DynPullType::Up,
            Pull::Down => DynPullType::Down,
        };
        pin.set_pull_type(pull);
        let mode = match config.mode {
            Mode::Free => DynFunction::Null,
            Mode::Input => DynFunction::Sio(DynSioConfig::Input),
            Mode::Output => {
                Self::set_latch(index, config.initial_high);
                DynFunction::Sio(DynSioConfig::Output)
            }
        };
        assert!(
            pin.try_set_function(mode).is_ok(),
            "Pico Bank0 GPIO function"
        );
    }

    fn save(&mut self, index: usize, config: Config) -> Result<(), u8> {
        let mut proposed = self.configs;
        proposed[index] = config;
        #[cfg(not(feature = "qemu-volatile"))]
        self.registry
            .as_mut()
            .ok_or(6u8)?
            .save(&mut crate::flash::Flash, BASE, proposed)
            .map_err(|error| match error {
                nrios_core::gpio::Error::Exhausted => 9u8,
                _ => 6u8,
            })?;
        self.configs = proposed;
        self.apply(index);
        Ok(())
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Option<Result<usize, u8>> {
        let result = match (frame.operation, frame.payload) {
            (protocol::GPIO_LIST, []) => Ok(()),
            (protocol::GPIO_CONFIGURE, &[pin, mode, initial, pull]) => {
                match (
                    PINS.iter().position(|&id| id == pin),
                    Config::from_bytes([mode, initial, pull]),
                ) {
                    (Some(index), Some(config)) => self.save(index, config),
                    (None, _) => Err(10),
                    (_, None) => Err(3),
                }
            }
            (protocol::GPIO_WRITE, &[pin, level @ 0..=1]) => {
                match PINS.iter().position(|&id| id == pin) {
                    Some(index) if self.configs[index].mode == Mode::Output => {
                        Self::set_latch(index, level != 0);
                        Ok(())
                    }
                    _ => Err(10),
                }
            }
            (protocol::GPIO_LIST | protocol::GPIO_CONFIGURE | protocol::GPIO_WRITE, _) => Err(3),
            _ => return None,
        };
        Some(result.map(|()| {
            out[0] = PINS.len() as u8;
            let sio = unsafe { &*super::hal::pac::SIO::ptr() };
            for (index, &number) in PINS.iter().enumerate() {
                let config = self.configs[index];
                let level = match config.mode {
                    Mode::Free => false,
                    Mode::Input => self.pins[index].as_input().is_high().unwrap_or(false),
                    Mode::Output => sio.gpio_out().read().bits() & (1 << number) != 0,
                };
                let [mode, initial, pull] = config.bytes();
                let at = 1 + index * 5;
                out[at..at + 5].copy_from_slice(&[number, mode, initial, pull, u8::from(level)]);
            }
            11
        }))
    }
}
