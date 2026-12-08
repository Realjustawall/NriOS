use crate::analog::{self, PWM_HZ, Pwm};
use esp_hal::gpio::{Flex, InputConfig, Level, OutputConfig, Pull};
use esp_hal::peripherals::{ADC1, GPIO, GPIO3, GPIO10, LEDC};
#[cfg(feature = "esp32c6")]
use esp_hal::peripherals::{GPIO0, GPIO22};
use esp_storage::FlashStorage;
use nrios_core::gpio::{self, Config, Mode, PINS, Registry};
use nrios_core::protocol;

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

    fn pin_is_free(&self, pin: u8) -> bool {
        PINS.iter().position(|&id| id == pin).is_none_or(|index| {
            self.registry
                .as_ref()
                .is_none_or(|r| r.configs()[index].mode == Mode::Free)
        })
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
                if registry.configs()[index].mode != Mode::Output {
                    return Err(10);
                }
                let gpio = GPIO::regs();
                if high == 1 {
                    gpio.out_w1ts().write(|w| unsafe { w.bits(1 << pin) });
                } else {
                    gpio.out_w1tc().write(|w| unsafe { w.bits(1 << pin) });
                }
                self.outputs[index] = high == 1;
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
