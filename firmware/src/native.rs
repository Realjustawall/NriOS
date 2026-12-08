use esp_hal::Blocking;
use esp_hal::interrupt::{InterruptHandler, Priority};
use esp_hal::time::Duration;
use esp_hal::timer::{OneShotTimer, systimer::Alarm};

#[path = "../../ports/common/riscv/scheduler.rs"]
mod shared;

pub use shared::{Access, TaskIo};
pub type Scheduler = shared::Scheduler<EspTimer>;

pub struct EspTimer(OneShotTimer<'static, Blocking>);

impl EspTimer {
    pub fn new(alarm: Alarm<'static>) -> Self {
        let mut timer = OneShotTimer::new(alarm);
        timer.set_interrupt_handler(InterruptHandler::new(unexpected_timer, Priority::Priority1));
        timer.unlisten();
        Self(timer)
    }
}

impl shared::SliceTimer for EspTimer {
    fn dispatch<T>(&mut self, enter: impl FnOnce() -> T) -> T {
        critical_section::with(|_| {
            self.0
                .schedule(Duration::from_micros(shared::QUANTUM_US as u64))
                .expect("fixed scheduler quantum");
            self.0.listen();
            let result = enter();
            self.0.unlisten();
            self.0.stop();
            self.0.clear_interrupt();
            result
        })
    }
}

extern "C" fn unexpected_timer() {
    // The alarm is armed only inside the task transition's critical section.
}
