#![no_std]
#![no_main]

#[cfg(all(
    feature = "signed-apps",
    not(any(feature = "protected-mpu", feature = "qemu-volatile"))
))]
compile_error!("The physical signed profile requires protected-mpu.");

#[cfg(not(feature = "qemu-volatile"))]
mod flash;
#[path = "../../common/pico_i2c.rs"]
mod i2c;
#[path = "../../common/pico_gpio.rs"]
mod modules;
#[path = "../../common/policy.rs"]
mod policy;
#[path = "../../common/pico_spi.rs"]
mod spi;

#[cfg(feature = "qemu-volatile")]
use rp2040_flash as _;
#[path = "../../thumb/runtime.rs"]
mod runtime;

use cortex_m_rt::entry;
use embedded_hal::pwm::SetDutyCycle;
use hal::clocks::Clock;
use hal::fugit::RateExtU32;
use hal::uart::{Enabled, UartPeripheral, ValidUartPinout};
use nrios_core::package::Target;
use nrios_core::protocol;
use policy::{SIGNED, parse as parse_package};
use rp2040_hal as hal;
use runtime::Serial;

const TARGET: Target = Target::Rp2040;
const CODE: usize = TARGET.limits().0;
const STACK: usize = TARGET.limits().1;
const CORE_HZ: u32 = 125_000_000;
const UART_CR1: usize = 0;
const FLASH_BYTES: u32 = 2 * 1024 * 1024;
const RAM_BYTES: u32 = 264 * 1024;
#[cfg(not(feature = "qemu-volatile"))]
const CAPACITY: u32 = nrios_core::store::REGION_LEN;
#[cfg(feature = "qemu-volatile")]
const CAPACITY: u32 = 0;

#[unsafe(link_section = ".boot2")]
#[used]
static BOOT2: [u8; 256] = rp2040_boot2::BOOT_LOADER_W25Q080;

#[cfg(not(feature = "qemu-volatile"))]
fn open_store() -> nrios_core::store::Store<flash::Flash> {
    nrios_core::store::Store::new_with_payload_offset(
        flash::Flash,
        0,
        CAPACITY,
        parse_package,
        SIGNED,
        256,
    )
    .expect("Pico flash geometry")
}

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

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        cortex_m::asm::nop();
    }
}

#[entry]
fn main() -> ! {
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
    .expect("Pico 12 MHz crystal");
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
    .expect("Pico UART0");
    let mut gpio = modules::Gpio::new([
        pins.gpio15.reconfigure().into_dyn_pin(),
        pins.gpio25.reconfigure().into_dyn_pin(),
    ]);
    let mut pwm = hal::pwm::Slices::new(device.PWM, &mut device.RESETS).pwm0;
    pwm.set_div_int(4);
    pwm.set_top(31_249);
    let mut pwm_pin = Some(pins.gpio16);
    let mut adc = hal::adc::Adc::new(device.ADC, &mut device.RESETS);
    let adc_pin = hal::adc::AdcPin::new(pins.gpio26.into_floating_input())
        .ok()
        .unwrap();
    adc.free_running(&adc_pin);
    if !SIGNED {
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
    let timer = hal::Timer::new(device.TIMER, &mut device.RESETS, &clocks);
    let mut bus = i2c::Bus::new(device.I2C0, clocks.system_clock.freq().to_Hz());
    let spi_select = (!SIGNED).then(|| {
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
    runtime::serve(Uart(uart), |frame, out| {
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
                let compare = (u32::from(level) * 31_250 / 255) as u16;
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
            (protocol::ADC_READ, []) => {
                out[..2].copy_from_slice(&adc.read_single().to_le_bytes());
                Some(Ok(2))
            }
            (
                protocol::PWM_INFO | protocol::PWM_WRITE | protocol::ADC_INFO | protocol::ADC_READ,
                _,
            ) => Some(Err(3)),
            _ => None,
        }
    })
}
