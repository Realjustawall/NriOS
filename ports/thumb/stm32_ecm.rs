use nrios_core::{ecm, protocol};

#[cfg(feature = "qemu-flash-protection")]
#[unsafe(no_mangle)]
static mut NRIOS_QEMU_FLASH_OPTIONS: [u32; 2] = super::QEMU_FLASH_OPTIONS_RESET;

#[cfg(feature = "qemu-flash-protection")]
pub fn fixture_registers() -> [u32; 2] {
    // Only the QEMU test harness updates this symbol through the debugger.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(NRIOS_QEMU_FLASH_OPTIONS)) }
}

#[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-flash-protection"))]
pub fn journal_write_allowed(report: ecm::Report) -> bool {
    report.flag(ecm::STM32_APP_FLASH_WRITE_PROTECTION) == Some(false)
}

pub fn command(
    frame: &protocol::Frame<'_>,
    out: &mut [u8],
    report: impl FnOnce() -> ecm::Report,
) -> Option<Result<usize, u8>> {
    #[cfg(any(not(feature = "qemu-volatile"), feature = "qemu-flash-protection"))]
    if matches!(
        (frame.operation, frame.payload),
        (protocol::INSTALL, _) | (protocol::REMOVE, [_, _, _, _])
    ) {
        return (!journal_write_allowed(report()))
            .then_some(Err(protocol::STM32_FLASH_WRITE_LOCKED));
    }
    if frame.operation != protocol::ECM_INFO {
        return None;
    }
    if !frame.payload.is_empty() {
        return Some(Err(3));
    }
    out[..ecm::LENGTH].copy_from_slice(&report().encode());
    Some(Ok(ecm::LENGTH))
}
