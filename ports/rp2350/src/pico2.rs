use crate::{board_io, runtime};
use rp235x_hal as hal;

pub const CORE_HZ: u32 = 150_000_000;
pub const FLASH_BYTES: u32 = 4 * 1024 * 1024;
pub const RAM_BYTES: u32 = 520 * 1024;

#[unsafe(link_section = ".start_block")]
#[used]
static IMAGE_DEF: hal::block::ImageDef = hal::block::ImageDef::secure_exe();

#[hal::entry]
fn main() -> ! {
    let (uart, _, extension) = board_io::init();
    // The scheduler saves basic exception frames and the app ABI is soft-float.
    cortex_m::Peripherals::take().unwrap().SCB.disable_fpu();
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    runtime::serve(uart, extension)
}
