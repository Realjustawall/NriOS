use esp_hal::efuse::{self, DIS_PAD_JTAG, DIS_USB_JTAG, SECURE_BOOT_EN, SOFT_DIS_JTAG};
use nrios_core::ecm::{
    DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE, ESP_USB_JTAG_DISABLE, Report,
    SECURE_BOOT_FUSE, Source,
};

#[cfg(feature = "esp32c3")]
const SOURCE: Source = Source::Esp32C3Efuse;
#[cfg(feature = "esp32c6")]
const SOURCE: Source = Source::Esp32C6Efuse;

pub fn report() -> Report {
    // These HAL helpers only read the documented security fields in block 0.
    let mut report = Report::new(SOURCE);
    report.record(SECURE_BOOT_FUSE, efuse::read_bit(SECURE_BOOT_EN));
    report.record(ESP_FLASH_ENCRYPTION, efuse::flash_encryption());
    report.record(DEBUG_DISABLE_FUSE, efuse::read_bit(DIS_PAD_JTAG));
    report.record(ESP_USB_JTAG_DISABLE, efuse::read_bit(DIS_USB_JTAG));
    report.record(
        ESP_SOFT_JTAG_DISABLE,
        efuse::read_field_le::<u8>(SOFT_DIS_JTAG).count_ones() & 1 != 0,
    );
    report
}
