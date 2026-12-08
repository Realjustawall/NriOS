#![allow(unexpected_cfgs)] // Include the physical STM32 firmware path in a host register fixture.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};

use nrios_core::protocol::{self, Frame};

#[path = "../../ports/stm32f100/src/modules.rs"]
mod modules;

const CORE_HZ: u32 = 8_000_000;
const ADC1: usize = 0x4001_2400;
const ADC_CONTROL: usize = ADC1 + 8;
const GPIOB: usize = 0x4001_0c00;
const GPIOC: usize = 0x4001_1000;
const TIM3: usize = 0x4000_0400;

#[derive(Default)]
struct Model {
    registers: BTreeMap<usize, u32>,
    writes: Vec<(usize, u32)>,
    sample: Option<u16>,
    calibration_stalled: bool,
}

thread_local! {
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

fn reg_read(address: usize) -> u32 {
    MODEL.with_borrow(|model| model.registers.get(&address).copied().unwrap_or_default())
}

fn reg_write(address: usize, mut value: u32) {
    MODEL.with_borrow_mut(|model| {
        model.writes.push((address, value));
        if address == ADC_CONTROL {
            if !model.calibration_stalled {
                value &= !0x0c; // RSTCAL and CAL clear on completion.
            }
            if value & (1 << 22) != 0
                && let Some(sample) = model.sample
            {
                model.registers.insert(ADC1, 1 << 1);
                model.registers.insert(ADC1 + 0x4c, u32::from(sample));
            }
        }
        model.registers.insert(address, value);
    });
}

mod clock {
    use super::Cell;

    pub struct Clock(Cell<u32>);

    impl Clock {
        pub fn new() -> Self {
            Self(Cell::new(0))
        }

        pub fn now_us(&self) -> u32 {
            let now = self.0.get() + 10;
            self.0.set(now);
            now
        }
    }
}

mod i2c {
    use super::Frame;

    pub struct Bus;

    impl Bus {
        pub const fn new() -> Self {
            Self
        }

        pub fn command(&mut self, _: &Frame<'_>, _: &mut [u8]) -> Option<Result<usize, u8>> {
            None
        }
    }
}

fn request(modules: &mut modules::Modules, operation: u8, payload: &[u8]) -> Result<Vec<u8>, u8> {
    let frame = Frame {
        version: 1,
        operation,
        request: 1,
        payload,
    };
    let mut out = [0; protocol::MAX_RESPONSE];
    modules
        .command(&frame, &mut out)
        .unwrap()
        .map(|size| out[..size].to_vec())
}

#[test]
fn pwm_configures_channel_three_and_preserves_i2c_pin_modes() {
    reg_write(GPIOB, 0x6600_0000);
    let mut modules = modules::Modules::new();
    assert_eq!(
        request(&mut modules, protocol::PWM_INFO, &[]),
        Ok(vec![0x10, 0xe8, 3, 0, 0])
    );
    assert_eq!(reg_read(TIM3), 0);
    for (duty, compare) in [(0, 0), (1, 3), (128, 501), (255, 1000)] {
        let expected = vec![0x10, 0xe8, 3, duty, 1];
        assert_eq!(
            request(&mut modules, protocol::PWM_WRITE, &[duty]),
            Ok(expected.clone())
        );
        assert_eq!(request(&mut modules, protocol::PWM_INFO, &[]), Ok(expected));
        assert_eq!(reg_read(TIM3 + 0x3c), compare);
    }
    assert_eq!(reg_read(TIM3 + 0x28), 7);
    assert_eq!(reg_read(TIM3 + 0x2c), 999);
    assert_eq!(reg_read(TIM3 + 0x1c), 0x68);
    assert_eq!(reg_read(TIM3 + 0x20), 1 << 8);
    assert_eq!(reg_read(GPIOB), 0x6600_000a);
}

#[test]
fn adc_calibrates_and_converts_then_powers_down_on_success_and_failure() {
    reg_write(GPIOC, 0x4444_4444);
    MODEL.with_borrow_mut(|model| model.sample = Some(0x0abc));
    let mut modules = modules::Modules::new();
    assert_eq!(
        request(&mut modules, protocol::ADC_READ, &[]),
        Ok(vec![0xbc, 0x0a])
    );
    assert_eq!(reg_read(GPIOC), 0x4444_4440);
    assert_eq!(reg_read(ADC1 + 0x34), 10);
    assert_eq!(reg_read(ADC1 + 0x0c), 7);
    MODEL.with_borrow(|model| {
        let controls = model
            .writes
            .iter()
            .filter_map(|&(address, value)| (address == ADC_CONTROL).then_some(value))
            .collect::<Vec<_>>();
        assert_eq!(controls, [1, 9, 5, 0x005e_0001, 0]);
    });

    MODEL.with_borrow_mut(|model| model.sample = None);
    assert_eq!(
        request(&mut modules, protocol::ADC_READ, &[]),
        Err(protocol::ADC_CONVERSION_FAILED)
    );
    assert_eq!(reg_read(ADC_CONTROL), 0);

    MODEL.with_borrow_mut(|model| model.calibration_stalled = true);
    assert_eq!(
        request(&mut modules, protocol::ADC_READ, &[]),
        Err(protocol::ADC_CONVERSION_FAILED)
    );
    assert_eq!(reg_read(ADC_CONTROL), 0);
}
