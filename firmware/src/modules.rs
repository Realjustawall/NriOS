use core::num::NonZeroU32;

use crate::analog::{self, PWM_HZ, Pwm};
use esp_hal::gpio::{Flex, InputConfig, Level, OutputConfig, Pull};
use esp_hal::peripherals::{ADC1, GPIO, GPIO3, GPIO10, LEDC};
#[cfg(feature = "esp32c6")]
use esp_hal::peripherals::{GPIO0, GPIO22};
use esp_storage::FlashStorage;
use nrios_core::gpio::{self, Config, Mode, PINS, Registry};
use nrios_core::protocol;
use nrios_core::resources::{ClaimError, PinLeases};

pub const BASE: u32 = 0x11_4000;
#[cfg(feature = "esp32c3")]
const ADC_PIN: u8 = 3;
#[cfg(feature = "esp32c6")]
const ADC_PIN: u8 = 0;
#[cfg(feature = "esp32c3")]
const PWM_PIN: u8 = 10;
#[cfg(feature = "esp32c6")]
const PWM_PIN: u8 = 22;

pub struct Modules {
    registry: Option<Registry>,
    gpio3: GPIO3<'static>,
    gpio10: GPIO10<'static>,
    outputs: [bool; PINS.len()],
    leases: PinLeases<{ PINS.len() }>,
    adc: ADC1<'static>,
    pwm: Pwm,
    #[cfg(feature = "esp32c6")]
    gpio0: GPIO0<'static>,
    #[cfg(feature = "esp32c6")]
    gpio22: GPIO22<'static>,
}

impl Modules {
    pub fn new(
        gpio3: GPIO3<'static>,
        gpio10: GPIO10<'static>,
        adc: ADC1<'static>,
        ledc: LEDC<'static>,
        #[cfg(feature = "esp32c6")] gpio0: GPIO0<'static>,
        #[cfg(feature = "esp32c6")] gpio22: GPIO22<'static>,
        registry: Option<Registry>,
    ) -> Self {
        let mut modules = Self {
            registry,
            gpio3,
            gpio10,
            outputs: [false; PINS.len()],
            leases: PinLeases::new(PINS),
            adc,
            pwm: Pwm::new(ledc),
            #[cfg(feature = "esp32c6")]
            gpio0,
            #[cfg(feature = "esp32c6")]
            gpio22,
        };
        for (index, &pin) in PINS.iter().enumerate() {
            let config = modules
                .registry
                .as_ref()
                .map_or_else(Config::default, |r| r.configs()[index]);
            modules.apply_managed(pin, config);
            modules.outputs[index] = config.initial_high;
        }
        modules
    }

    fn apply_managed(&mut self, pin: u8, config: Config) {
        let mut gpio = match pin {
            3 => Flex::new(self.gpio3.reborrow()),
            10 => Flex::new(self.gpio10.reborrow()),
            _ => unreachable!(),
        };
        Self::apply(&mut gpio, config);
    }

    fn apply(pin: &mut Flex<'_>, config: Config) {
        pin.set_output_enable(false);
        pin.set_input_enable(false);
        let pull = match config.pull {
            gpio::Pull::Floating => Pull::None,
            gpio::Pull::Up => Pull::Up,
            gpio::Pull::Down => Pull::Down,
        };
        pin.apply_input_config(&InputConfig::default().with_pull(pull));
        match config.mode {
            Mode::Free => {}
            Mode::Input => pin.set_input_enable(true),
            Mode::Output => {
                pin.apply_output_config(&OutputConfig::default());
                pin.set_level(if config.initial_high {
                    Level::High
                } else {
                    Level::Low
                });
                pin.set_output_enable(true);
            }
        }
    }

    fn managed(&self, pin: u8) -> bool {
        PINS.iter().position(|&id| id == pin).is_some_and(|index| {
            self.registry
                .as_ref()
                .is_some_and(|r| r.configs()[index].mode != Mode::Free)
        })
    }

    fn pin_is_free(&self, pin: u8) -> bool {
        !self.managed(pin) && self.leases.owner(pin).is_none()
    }

    fn write_managed(&mut self, pin: u8, high: bool) {
        let gpio = GPIO::regs();
        if high {
            gpio.out_w1ts().write(|w| unsafe { w.bits(1 << pin) });
        } else {
            gpio.out_w1tc().write(|w| unsafe { w.bits(1 << pin) });
        }
        let index = PINS
            .iter()
            .position(|&id| id == pin)
            .expect("validated managed pin");
        self.outputs[index] = high;
    }

    fn make_safe(&mut self, pin: u8) {
        self.apply_managed(pin, Config::default());
        self.write_managed(pin, false);
    }

    pub fn release_for_task(&mut self, id: u32) {
        if let Some(app) = NonZeroU32::new(id) {
            for pin in self.leases.release_all(app).into_iter().flatten() {
                self.make_safe(pin);
            }
        }
    }

    fn owners(&self, response: &mut [u8]) -> usize {
        #[cfg(feature = "esp32c3")]
        const TRACKED: &[u8] = &PINS;
        #[cfg(feature = "esp32c6")]
        const TRACKED: &[u8] = &[0, 3, 10, 22];
        response[0] = u8::from(!crate::policy::SIGNED && self.registry.is_some());
        response[1] = TRACKED.len() as u8;
        let mut cursor = 2;
        for &pin in TRACKED {
            let (kind, id) = if let Some(owner) = self.leases.owner(pin) {
                (3, owner.get())
            } else if pin == PWM_PIN && self.pwm.duty.is_some() {
                (2, 0)
            } else if self.managed(pin) {
                (1, 0)
            } else {
                (0, 0)
            };
            response[cursor..cursor + 2].copy_from_slice(&[pin, kind]);
            response[cursor + 2..cursor + 6].copy_from_slice(&id.to_le_bytes());
            cursor += 6;
        }
        cursor
    }

    fn pwm_status(&self, response: &mut [u8]) -> usize {
        let [lo, hi] = PWM_HZ.to_le_bytes();
        response[..5].copy_from_slice(&[
            PWM_PIN,
            lo,
            hi,
            self.pwm.duty.unwrap_or(0),
            u8::from(self.pwm.duty.is_some()),
        ]);
        5
    }

    fn adc_read(&mut self) -> Result<u16, u8> {
        if !self.pin_is_free(ADC_PIN) {
            return Err(10);
        }
        #[cfg(feature = "esp32c3")]
        {
            let sample = analog::read(self.adc.reborrow(), self.gpio3.reborrow());
            self.apply_managed(ADC_PIN, Config::default());
            sample
        }
        #[cfg(feature = "esp32c6")]
        analog::read(self.adc.reborrow(), self.gpio0.reborrow())
    }

    pub fn command(
        &mut self,
        flash: &mut FlashStorage<'static>,
        operation: u8,
        payload: &[u8],
        response: &mut [u8],
    ) -> Result<usize, u8> {
        match (operation, payload) {
            (protocol::GPIO_OWNERS, []) => return Ok(self.owners(response)),
            (protocol::GPIO_OWNERS, _) => return Err(3),
            (protocol::PWM_INFO, []) => return Ok(self.pwm_status(response)),
            (protocol::PWM_WRITE, _) if crate::policy::SIGNED => return Err(13),
            (protocol::PWM_WRITE, &[duty]) => {
                if !self.pin_is_free(PWM_PIN) {
                    return Err(10);
                }
                #[cfg(feature = "esp32c3")]
                self.pwm.write(self.gpio10.reborrow(), duty)?;
                #[cfg(feature = "esp32c6")]
                self.pwm.write(self.gpio22.reborrow(), duty)?;
                return Ok(self.pwm_status(response));
            }
            (protocol::ADC_INFO, []) => {
                response[..3].copy_from_slice(&[ADC_PIN, 12, 2]);
                return Ok(3);
            }
            (protocol::ADC_READ, []) => {
                response[..2].copy_from_slice(&self.adc_read()?.to_le_bytes());
                return Ok(2);
            }
            (
                protocol::PWM_INFO | protocol::PWM_WRITE | protocol::ADC_INFO | protocol::ADC_READ,
                _,
            ) => return Err(3),
            _ => {}
        }

        let registry = self.registry.as_mut().ok_or(6u8)?;
        match (operation, payload) {
            (protocol::GPIO_LIST, []) => {}
            (protocol::GPIO_CONFIGURE, &[pin, mode, initial, pull]) => {
                let index = PINS.iter().position(|&id| id == pin).ok_or(10u8)?;
                if self.leases.owner(pin).is_some() {
                    return Err(10);
                }
                let config = Config::from_bytes([mode, initial, pull]).ok_or(3u8)?;
                let mut configs = *registry.configs();
                configs[index] = config;
                registry
                    .save(flash, BASE, configs)
                    .map_err(|error| match error {
                        gpio::Error::Exhausted => 9u8,
                        _ => 6u8,
                    })?;
                if pin == PWM_PIN {
                    self.pwm.duty = None;
                }
                self.apply_managed(pin, config);
                self.outputs[index] = config.initial_high;
            }
            (protocol::GPIO_WRITE, &[pin, high @ 0..=1]) => {
                let index = PINS.iter().position(|&id| id == pin).ok_or(10u8)?;
                if registry.configs()[index].mode != Mode::Output
                    || self.leases.owner(pin).is_some()
                {
                    return Err(10);
                }
                self.write_managed(pin, high == 1);
            }
            _ => return Err(3),
        }
        let registry = self.registry.as_ref().ok_or(6u8)?;
        response[0] = PINS.len() as u8;
        for (index, &pin) in PINS.iter().enumerate() {
            let config = registry.configs()[index];
            let at = 1 + index * 5;
            let high = match config.mode {
                Mode::Input => GPIO::regs().in_().read().bits() & (1 << pin) != 0,
                Mode::Output => self.outputs[index],
                Mode::Free => false,
            };
            response[at..at + 5].copy_from_slice(&[
                pin,
                config.mode as u8,
                u8::from(config.initial_high),
                config.pull as u8,
                u8::from(high),
            ]);
        }
        Ok(1 + PINS.len() * 5)
    }
}

impl crate::native::TaskIo for Modules {
    fn pin_call(&mut self, operation: u32, app_id: u32, pin: u32, argument: u32) -> u32 {
        if crate::policy::SIGNED || self.registry.is_none() {
            return 3;
        }
        let (Ok(pin), Some(app)) = (u8::try_from(pin), NonZeroU32::new(app_id)) else {
            return 1;
        };
        if !PINS.contains(&pin) || argument > 1 || (operation == 8 && argument != 0) {
            return 1;
        }
        match operation {
            6 => {
                let occupied = self.managed(pin) || (pin == PWM_PIN && self.pwm.duty.is_some());
                match self.leases.claim(pin, app, occupied) {
                    Ok(true) => {
                        let config = Config {
                            mode: Mode::Output,
                            initial_high: argument == 1,
                            pull: gpio::Pull::Floating,
                        };
                        self.apply_managed(pin, config);
                        self.write_managed(pin, argument == 1);
                        0
                    }
                    Ok(false) => 0,
                    Err(ClaimError::Busy) => 2,
                    Err(ClaimError::Unsupported) => 1,
                }
            }
            7 if self.leases.owner(pin) == Some(app) => {
                self.write_managed(pin, argument == 1);
                0
            }
            8 if self.leases.release(pin, app) => {
                self.make_safe(pin);
                0
            }
            7 | 8 => 2,
            _ => 1,
        }
    }

    fn release_all(&mut self, app_id: u32) {
        self.release_for_task(app_id);
    }
}
