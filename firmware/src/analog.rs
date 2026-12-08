use esp_hal::analog::adc::{Adc, AdcChannel, AdcConfig, Attenuation, RegisterAccess};
use esp_hal::gpio::interconnect::PeripheralOutput;
use esp_hal::gpio::{AnalogPin, DriveMode, NoPin};
use esp_hal::ledc::channel::{self, Channel, ChannelHW, ChannelIFace};
use esp_hal::ledc::timer::{self, Timer, TimerIFace};
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed};
use esp_hal::peripherals::{ADC1, LEDC};
use esp_hal::time::{Instant, Rate};
use nrios_core::protocol;

pub const PWM_HZ: u16 = 1_000;
const PWM_PERIOD: u32 = 1 << 10;

pub struct Pwm {
    instance: Option<LEDC<'static>>,
    timer: Option<Timer<'static, LowSpeed>>,
    pub duty: Option<u8>,
}

impl Pwm {
    pub const fn new(instance: LEDC<'static>) -> Self {
        Self {
            instance: Some(instance),
            timer: None,
            duty: None,
        }
    }

    pub fn write<'d>(&mut self, pin: impl PeripheralOutput<'d>, duty: u8) -> Result<(), u8> {
        if let Some(instance) = self.instance.take() {
            let mut ledc = Ledc::new(instance);
            ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
            let mut timer = ledc.timer::<LowSpeed>(timer::Number::Timer0);
            timer
                .configure(timer::config::Config {
                    duty: timer::config::Duty::Duty10Bit,
                    clock_source: timer::LSClockSource::APBClk,
                    frequency: Rate::from_hz(u32::from(PWM_HZ)),
                })
                .map_err(|_| 10u8)?;
            self.timer = Some(timer);
        }
        let raw = (u32::from(duty) * PWM_PERIOD + 127) / 255;
        if self.duty.is_none() {
            let mut channel = Channel::<LowSpeed>::new(channel::Number::Channel0, pin);
            channel
                .configure(channel::config::Config {
                    timer: self.timer.as_ref().ok_or(10u8)?,
                    duty_pct: 0,
                    drive_mode: DriveMode::PushPull,
                })
                .map_err(|_| 10u8)?;
            channel.set_duty_hw(raw);
        } else {
            // Keep the existing GPIO matrix route when changing duty.
            Channel::<LowSpeed>::new(channel::Number::Channel0, NoPin).set_duty_hw(raw);
        }
        self.duty = Some(duty);
        Ok(())
    }
}

pub fn read(adc: ADC1<'_>, pin: impl AnalogPin + AdcChannel) -> Result<u16, u8> {
    let mut config = AdcConfig::new();
    let mut pin = config.enable_pin(pin, Attenuation::_11dB);
    let mut adc = Adc::new(adc, config);
    let started = Instant::now();
    loop {
        if let Ok(sample) = adc.read_oneshot(&mut pin) {
            return Ok(sample);
        }
        if started.elapsed().as_micros() >= 2_000 {
            ADC1::reset();
            return Err(protocol::ADC_CONVERSION_FAILED);
        }
    }
}
