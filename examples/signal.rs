#![no_std]
#![no_main]

use core::ffi::c_void;

#[unsafe(no_mangle)]
pub extern "C" fn nrios_app_main(
    emit: extern "C" fn(*mut c_void, u32) -> i32,
    context: *mut c_void,
) -> i32 {
    if emit(context, 202) == 0 { 203 } else { -1 }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
