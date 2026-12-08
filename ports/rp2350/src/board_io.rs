#[path = "../../common/pico_i2c.rs"]
mod i2c;
#[path = "../../common/pico_gpio.rs"]
mod modules;
#[path = "../../common/pico_spi.rs"]
mod spi;

use crate::Serial;
use embedded_hal::pwm::SetDutyCycle;
use hal::clocks::Clock;
use hal::fugit::RateExtU32;
use hal::uart::{Enabled, UartPeripheral, ValidUartPinout};
use nrios_core::protocol::{self, Frame};
use rp235x_hal as hal;

struct Uart<P: ValidUartPinout<hal::pac::UART0>>(UartPeripheral<Enabled, hal::pac::UART0, P>);

impl<P: ValidUartPinout<hal::pac::UART0>> Serial for Uart<P> {
    fn receive(&mut self) -> Result<Option<u8>, ()> {
        let mut buffer = [0];
        match self.0.read_raw(&mut buffer) {
            Ok(0) | Err(nb::Error::WouldBlock) => Ok(None),
            Ok(_) => Ok(Some(buffer[0])),
            Err(nb::Error::Other(_)) => Err(()),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.0.write_full_blocking(bytes);
    }
}

pub fn init() -> (
    impl Serial,
    u32,
    impl FnMut(&Frame<'_>, &mut [u8]) -> Option<Result<usize, u8>>,
) {
    let mut device = hal::pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(device.WATCHDOG);
    let clocks = hal::clocks::init_clocks_and_plls(
        12_000_000,
        device.XOSC,
        device.CLOCKS,
        device.PLL_SYS,
        device.PLL_USB,
        &mut device.RESETS,
        &mut watchdog,
    )
    .ok()
    .expect("Pico 2 12 MHz crystal");
    let sio = hal::Sio::new(device.SIO);
    let pins = hal::gpio::Pins::new(
        device.IO_BANK0,
        device.PADS_BANK0,
        sio.gpio_bank0,
        &mut device.RESETS,
    );
    let uart = UartPeripheral::new(
        device.UART0,
        (
            pins.gpio0.into_function::<hal::gpio::FunctionUart>(),
            pins.gpio1.into_function::<hal::gpio::FunctionUart>(),
        ),
        &mut device.RESETS,
    )
    .enable(
        hal::uart::UartConfig::new(
            115_200.Hz(),
            hal::uart::DataBits::Eight,
            None,
            hal::uart::StopBits::One,
        ),
        clocks.peripheral_clock.freq(),
    )
    .expect("Pico 2 UART0");
    let mut gpio = modules::Gpio::new([
        pins.gpio15.reconfigure().into_dyn_pin(),
        pins.gpio25.reconfigure().into_dyn_pin(),
    ]);
    let mut pwm = hal::pwm::Slices::new(device.PWM, &mut device.RESETS).pwm0;
    pwm.set_div_int(5);
    pwm.set_top(29_999);
    let mut pwm_pin = Some(pins.gpio16);
    let mut adc = hal::adc::Adc::new(device.ADC, &mut device.RESETS);
    let adc_pin = hal::adc::AdcPin::new(pins.gpio26.into_floating_input())
        .ok()
        .unwrap();
    adc.free_running(&adc_pin);
    if !crate::SIGNED {
        // I2C0 owns GP4/GP5. The bus requires external 3.3 V pull-ups.
        let _sda = pins
            .gpio4
            .into_floating_input()
            .into_function::<hal::gpio::FunctionI2c>();
        let _scl = pins
            .gpio5
            .into_floating_input()
            .into_function::<hal::gpio::FunctionI2c>();
    }
    let timer = hal::Timer::new_timer0(device.TIMER0, &mut device.RESETS, &clocks);
    let mut bus = i2c::Bus::new(device.I2C0, clocks.system_clock.freq().to_Hz());
    let spi_select = (!crate::SIGNED).then(|| {
        let select = pins
            .gpio9
            .into_floating_input()
            .into_push_pull_output_in_state(embedded_hal::digital::PinState::High);
        let _miso = pins
            .gpio8
            .into_floating_input()
            .into_function::<hal::gpio::FunctionSpi>();
        let _clock = pins.gpio10.into_function::<hal::gpio::FunctionSpi>();
        let _mosi = pins.gpio11.into_function::<hal::gpio::FunctionSpi>();
        select
    });
    let mut spi = spi::Bus::new(
        device.SPI1,
        spi_select,
        clocks.peripheral_clock.freq().to_Hz(),
    );
    let mut duty = 0u8;
    let system_hz = clocks.system_clock.freq().to_Hz();
    let extension = move |frame: &Frame<'_>, out: &mut [u8]| {
        if frame.operation == protocol::ECM_INFO {
            return Some(crate::ecm::reply(frame.payload, out, || {
                crate::ecm::hardware_report(&device.OTP)
            }));
        }
        if let Some(result) = gpio.command(frame, out) {
            return Some(result);
        }
        if let Some(result) =
            bus.command(frame, out, &mut device.RESETS, || timer.get_counter_low())
        {
            return Some(result);
        }
        if let Some(result) =
            spi.command(frame, out, &mut device.RESETS, || timer.get_counter_low())
        {
            return Some(result);
        }
        let mut pwm_status = |duty, active| {
            out[..5].copy_from_slice(&[16, 0xe8, 3, duty, u8::from(active)]);
            5
        };
        match (frame.operation, frame.payload) {
            (protocol::PWM_INFO, []) => Some(Ok(pwm_status(duty, pwm_pin.is_none()))),
            (protocol::PWM_WRITE, &[level]) => {
                duty = level;
                let compare = (u32::from(level) * 30_000 / 255) as u16;
                pwm.channel_a.set_duty_cycle(compare).unwrap();
                if let Some(pin) = pwm_pin.take() {
                    pwm.channel_a.output_to(pin);
                    pwm.enable();
                }
                Some(Ok(pwm_status(duty, pwm_pin.is_none())))
            }
            (protocol::ADC_INFO, []) => {
                out[..3].copy_from_slice(&[26, 12, 2]);
                Some(Ok(3))
            }
            (protocol::ADC_READ, []) => Some(
                adc.read_single()
                    .map(|sample| {
                        out[..2].copy_from_slice(&sample.to_le_bytes());
                        2
                    })
                    .map_err(|_| protocol::ADC_CONVERSION_FAILED),
            ),
            (
                protocol::PWM_INFO | protocol::PWM_WRITE | protocol::ADC_INFO | protocol::ADC_READ,
                _,
            ) => Some(Err(3)),
            _ => None,
        }
    };
    (Uart(uart), system_hz, extension)
}
