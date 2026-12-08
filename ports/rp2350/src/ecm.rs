pub fn reply(
    payload: &[u8],
    out: &mut [u8],
    report: impl FnOnce() -> nrios_core::ecm::Report,
) -> Result<usize, u8> {
    if !payload.is_empty() {
        return Err(3);
    }
    out[..nrios_core::ecm::LENGTH].copy_from_slice(&report().encode());
    Ok(nrios_core::ecm::LENGTH)
}

#[cfg(feature = "pico2")]
use nrios_core::ecm::{self, Report, Source};
#[cfg(feature = "pico2")]
use rp235x_hal::{
    pac::OTP,
    rom_data::{self, sys_info_api},
};

// The documented DEBUGEN and DEBUGEN_LOCK fields are core 0, core 0 Secure,
// core 1, core 1 Secure, and miscellaneous debug components.
#[cfg(feature = "pico2")]
const DEBUG_FIELDS: u32 = 0x10f;

#[cfg(feature = "pico2")]
pub fn hardware_report(otp: &OTP) -> Report {
    let mut report = Report::new(Source::Rp2350);
    if let Ok(Some(critical)) = sys_info_api::otp_critical_register() {
        report.record(ecm::SECURE_BOOT_FUSE, critical.secure_boot_enabled());
        report.record(
            ecm::SECURE_DEBUG_DISABLE_FUSE,
            critical.secure_debug_disabled(),
        );
        report.record(ecm::DEBUG_DISABLE_FUSE, critical.debug_disabled());
        report.record(ecm::RISCV_DISABLE_FUSE, critical.risc_disabled());
        report.record(
            ecm::GLITCH_DETECTOR_FUSE,
            critical.glitch_detector_enabled(),
        );
    }
    report.record(
        ecm::DEBUG_OVERRIDE_SET,
        otp.debugen().read().bits() & DEBUG_FIELDS != 0,
    );
    report.record(
        ecm::DEBUG_OVERRIDES_LOCKED,
        otp.debugen_lock().read().bits() & DEBUG_FIELDS == DEBUG_FIELDS,
    );
    // Read the boot-type byte directly. The HAL's typed BootInfo decoder
    // interprets the type before masking the independent chained flag.
    let mut words = [0u32; 5];
    let flag = sys_info_api::GetSysInfoFlag::BootInfo as u32;
    let count = unsafe { rom_data::get_sys_info(words.as_mut_ptr(), words.len(), flag) };
    if count == words.len() as i32 && words[0] == flag {
        let (boot, chained) = ecm::rp2350_boot_type((words[1] >> 8) as u8);
        report.boot = boot;
        report.chained = Some(chained);
    }
    report
}
