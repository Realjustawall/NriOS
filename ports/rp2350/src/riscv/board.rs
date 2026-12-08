use crate::{MachineTimer, board_io};
use rp235x_hal as hal;

#[hal::entry]
fn main() -> ! {
    let (uart, system_hz, extension) = board_io::init();
    let sio = unsafe { &*hal::pac::SIO::ptr() };
    sio.mtime_ctrl()
        .modify(|_, w| w.en().set_bit().fullspeed().set_bit());
    let timer = MachineTimer::new(
        sio.mtime().as_ptr() as usize,
        sio.mtimecmp().as_ptr() as usize,
        system_hz / 1_000_000,
    );
    crate::serve(uart, timer, true, extension)
}
